//! The order book: a flat array of price levels, a three-level bitmap to jump to the next
//! occupied price, and orders in a slab threaded onto two linked lists (per level, per owner).
//!
//! Bids and asks share the arrays. That works because the book is never crossed: every occupied
//! level at or below `best_bid` is a bid and every one at or above `best_ask` is an ask.

use crate::types::*;

pub const NIL: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
pub struct Order {
    pub qty: Qty,
    pub price: Price,
    pub owner: AcctId,
    pub side: Side,
    live: bool,
    /// Bumped every time the slot is reused, so an old id can't touch a new order.
    gen: u32,
    next: u32,
    prev: u32,
    own_next: u32,
    own_prev: u32,
}

#[derive(Clone, Copy)]
struct Level {
    qty: Qty,
    head: u32,
    tail: u32,
}

/// One bit per price, summarised twice: a set bit in `l1` means that word of `l0` is non-zero.
#[derive(Clone)]
struct Bitmap {
    l0: Vec<u64>,
    l1: Vec<u64>,
    l2: Vec<u64>,
}

impl Bitmap {
    fn new(n: usize) -> Self {
        let a = n.div_ceil(64);
        let b = a.div_ceil(64);
        Bitmap { l0: vec![0; a], l1: vec![0; b], l2: vec![0; b.div_ceil(64)] }
    }
    fn set(&mut self, i: usize) {
        self.l0[i >> 6] |= 1 << (i & 63);
        self.l1[i >> 12] |= 1 << ((i >> 6) & 63);
        self.l2[i >> 18] |= 1 << ((i >> 12) & 63);
    }
    fn clear(&mut self, i: usize) {
        self.l0[i >> 6] &= !(1 << (i & 63));
        if self.l0[i >> 6] == 0 {
            self.l1[i >> 12] &= !(1 << ((i >> 6) & 63));
            if self.l1[i >> 12] == 0 {
                self.l2[i >> 18] &= !(1 << ((i >> 12) & 63));
            }
        }
    }
    /// Lowest set bit strictly above `i`.
    fn above(&self, i: usize) -> Option<usize> {
        fn hi(word: u64, bit: usize) -> u64 {
            if bit == 63 { 0 } else { word & (!0 << (bit + 1)) }
        }
        let w = hi(self.l0[i >> 6], i & 63);
        if w != 0 {
            return Some((i >> 6 << 6) + w.trailing_zeros() as usize);
        }
        let j = i >> 6;
        let w = hi(self.l1[j >> 6], j & 63);
        let j = if w != 0 {
            (j >> 6 << 6) + w.trailing_zeros() as usize
        } else {
            let k = j >> 6;
            let mut word = k >> 6;
            let mut w = hi(self.l2[word], k & 63);
            while w == 0 {
                word += 1;
                w = *self.l2.get(word)?;
            }
            let k = (word << 6) + w.trailing_zeros() as usize;
            (k << 6) + self.l1[k].trailing_zeros() as usize
        };
        Some((j << 6) + self.l0[j].trailing_zeros() as usize)
    }
    /// Highest set bit strictly below `i`.
    fn below(&self, i: usize) -> Option<usize> {
        fn lo(word: u64, bit: usize) -> u64 {
            word & ((1u64 << bit) - 1)
        }
        fn top(word: u64) -> usize {
            63 - word.leading_zeros() as usize
        }
        let w = lo(self.l0[i >> 6], i & 63);
        if w != 0 {
            return Some((i >> 6 << 6) + top(w));
        }
        let j = i >> 6;
        let w = lo(self.l1[j >> 6], j & 63);
        let j = if w != 0 {
            (j >> 6 << 6) + top(w)
        } else {
            let k = j >> 6;
            let mut word = k >> 6;
            let mut w = lo(self.l2[word], k & 63);
            while w == 0 {
                word = word.checked_sub(1)?;
                w = self.l2[word];
            }
            let k = (word << 6) + top(w);
            (k << 6) + top(self.l1[k])
        };
        Some((j << 6) + top(self.l0[j]))
    }
}

#[derive(Clone)]
pub struct Book {
    levels: Vec<Level>,
    bits: Bitmap,
    slab: Vec<Order>,
    free: Vec<u32>,
    own_head: Vec<u32>,
    bid: Option<Price>,
    ask: Option<Price>,
    live: usize,
}

fn id_of(gen: u32, slot: u32) -> OrderId {
    (gen as u64) << 32 | slot as u64
}

impl Book {
    pub fn new(max_ticks: Price, accounts: u32) -> Self {
        Book {
            levels: vec![Level { qty: 0, head: NIL, tail: NIL }; max_ticks as usize],
            bits: Bitmap::new(max_ticks as usize),
            slab: Vec::new(),
            free: Vec::new(),
            own_head: vec![NIL; accounts as usize],
            bid: None,
            ask: None,
            live: 0,
        }
    }

    pub fn best_bid(&self) -> Option<Price> {
        self.bid
    }
    pub fn best_ask(&self) -> Option<Price> {
        self.ask
    }
    pub fn best(&self, side: Side) -> Option<Price> {
        match side {
            Side::Bid => self.bid,
            Side::Ask => self.ask,
        }
    }
    pub fn level_qty(&self, price: Price) -> Qty {
        self.levels[price as usize].qty
    }
    pub fn len(&self) -> usize {
        self.live
    }
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub fn get(&self, id: OrderId) -> Option<&Order> {
        let o = self.slab.get(id as u32 as usize)?;
        (o.live && o.gen == (id >> 32) as u32).then_some(o)
    }
    /// The oldest order at `price`.
    pub fn front(&self, price: Price) -> Option<OrderId> {
        let h = self.levels[price as usize].head;
        (h != NIL).then(|| id_of(self.slab[h as usize].gen, h))
    }
    pub fn first_owned(&self, owner: AcctId) -> Option<OrderId> {
        let h = self.own_head[owner as usize];
        (h != NIL).then(|| id_of(self.slab[h as usize].gen, h))
    }

    /// Adds a resting order at the back of its price level. The caller guarantees it doesn't cross.
    pub fn insert(&mut self, side: Side, price: Price, qty: Qty, owner: AcctId) -> OrderId {
        debug_assert!(qty > 0);
        debug_assert!(match side {
            Side::Bid => self.ask.is_none_or(|a| price < a),
            Side::Ask => self.bid.is_none_or(|b| price > b),
        });
        let slot = self.free.pop().unwrap_or_else(|| {
            self.slab.push(Order {
                qty: 0, price: 0, owner: 0, side, live: false, gen: 0,
                next: NIL, prev: NIL, own_next: NIL, own_prev: NIL,
            });
            (self.slab.len() - 1) as u32
        });
        let tail = self.levels[price as usize].tail;
        let own = self.own_head[owner as usize];
        let gen = self.slab[slot as usize].gen;
        self.slab[slot as usize] = Order {
            qty, price, owner, side, live: true, gen,
            next: NIL, prev: tail, own_next: own, own_prev: NIL,
        };
        if own != NIL {
            self.slab[own as usize].own_prev = slot;
        }
        self.own_head[owner as usize] = slot;

        let level = &mut self.levels[price as usize];
        level.qty += qty;
        level.tail = slot;
        if tail == NIL {
            level.head = slot;
            self.bits.set(price as usize);
            match side {
                Side::Bid => self.bid = Some(self.bid.map_or(price, |b| b.max(price))),
                Side::Ask => self.ask = Some(self.ask.map_or(price, |a| a.min(price))),
            }
        } else {
            self.slab[tail as usize].next = slot;
        }
        self.live += 1;
        id_of(gen, slot)
    }

    /// Takes `by` lots off a live order, keeping its place in the queue. `by` must be less than its size.
    pub fn reduce(&mut self, id: OrderId, by: Qty) {
        let o = &mut self.slab[id as u32 as usize];
        debug_assert!(o.live && by < o.qty);
        o.qty -= by;
        self.levels[o.price as usize].qty -= by;
    }

    /// Removes an order. Returns what was left of it, or `None` if the id is no longer live.
    pub fn cancel(&mut self, id: OrderId) -> Option<Order> {
        let o = *self.get(id)?;
        let slot = id as u32;
        match o.prev {
            NIL => self.levels[o.price as usize].head = o.next,
            p => self.slab[p as usize].next = o.next,
        }
        match o.next {
            NIL => self.levels[o.price as usize].tail = o.prev,
            n => self.slab[n as usize].prev = o.prev,
        }
        match o.own_prev {
            NIL => self.own_head[o.owner as usize] = o.own_next,
            p => self.slab[p as usize].own_next = o.own_next,
        }
        if o.own_next != NIL {
            self.slab[o.own_next as usize].own_prev = o.own_prev;
        }
        let s = &mut self.slab[slot as usize];
        s.live = false;
        s.gen = s.gen.wrapping_add(1);
        self.free.push(slot);
        self.live -= 1;

        let level = &mut self.levels[o.price as usize];
        level.qty -= o.qty;
        if level.head == NIL {
            let p = o.price as usize;
            self.bits.clear(p);
            if self.bid == Some(o.price) {
                self.bid = self.bits.below(p).map(|x| x as Price);
            } else if self.ask == Some(o.price) {
                self.ask = self.bits.above(p).map(|x| x as Price);
            }
        }
        Some(o)
    }

    /// The next occupied level away from the spread.
    pub fn next_level(&self, side: Side, price: Price) -> Option<Price> {
        match side {
            Side::Bid => self.bits.below(price as usize),
            Side::Ask => self.bits.above(price as usize),
        }
        .map(|x| x as Price)
    }

    /// Every live order, bids then asks, best price first, oldest first.
    pub fn orders(&self, side: Side) -> impl Iterator<Item = (OrderId, &Order)> + '_ {
        let mut price = self.best(side);
        let mut slot = price.map_or(NIL, |p| self.levels[p as usize].head);
        std::iter::from_fn(move || {
            while slot == NIL {
                price = self.next_level(side, price?);
                slot = self.levels[price? as usize].head;
            }
            let o = &self.slab[slot as usize];
            let id = id_of(o.gen, slot);
            slot = o.next;
            Some((id, o))
        })
    }

    /// Full structural audit. Slow; used by tests and the simulator.
    pub fn check(&self) -> Result<(), String> {
        if let (Some(b), Some(a)) = (self.bid, self.ask) {
            if b >= a {
                return Err(format!("book crossed: bid {b} >= ask {a}"));
            }
        }
        let mut seen = 0;
        for side in [Side::Bid, Side::Ask] {
            let mut sum = 0;
            let mut at = None;
            for (id, o) in self.orders(side) {
                if o.side != side || o.qty <= 0 || self.get(id).is_none() {
                    return Err(format!("bad order {id:#x} on {side:?}: {o:?}"));
                }
                if at != Some(o.price) {
                    if let Some(p) = at {
                        if self.level_qty(p) != sum {
                            return Err(format!("level {p} says {} but holds {sum}", self.level_qty(p)));
                        }
                    }
                    at = Some(o.price);
                    sum = 0;
                }
                sum += o.qty;
                seen += 1;
            }
            if let Some(p) = at {
                if self.level_qty(p) != sum {
                    return Err(format!("level {p} says {} but holds {sum}", self.level_qty(p)));
                }
            }
        }
        if seen != self.live || self.live + self.free.len() != self.slab.len() {
            return Err(format!("{seen} orders reachable, {} live", self.live));
        }
        Ok(())
    }
}
