//! The crash-day file: real trades in 250 ms buckets, real ask-side depth, real open interest.
//! Little-endian `u32`s throughout, so the browser and the CLI read the same bytes.

pub const MAGIC: u32 = 0x3154_4B42; // "BKT1"
pub const QUANTILES: usize = 64;

/// Distances from the price at which depth is recorded, and where the makers quote. Parts per million.
pub const LADDER: [i64; 23] = [
    20, 50, 100, 200, 350, 500, 750, 1_000, 1_500, 2_000, 3_000, 4_500, 6_500, 8_500, 10_000, 15_000, 20_000, 25_000,
    30_000, 35_000, 40_000, 45_000, 50_000,
];
/// Cumulative lots offered out to each `LADDER` distance.
pub type Depth = [u32; LADDER.len()];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// Last trade price in the bucket, in ticks (carried forward if nothing traded).
    pub price: u32,
    /// Lots bought and sold by the aggressive side.
    pub buy: u32,
    pub sell: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tape {
    pub step_ms: u32,
    /// Seconds since the Unix epoch.
    pub start_s: u32,
    pub ticks_per_usd: u32,
    /// Price just before the window opens.
    pub open: u32,
    /// Open interest when the window opens, in lots.
    pub open_interest: u32,
    /// Accounts net long per account net short, in parts per million.
    pub long_short_ppm: u32,
    /// Prices splitting the day's earlier volume into equal parts.
    pub entries: Vec<u32>,
    /// (step, cumulative lots offered), about every 30 s.
    pub depth: Vec<(u32, Depth)>,
    /// (step, lots) every five minutes.
    pub interest: Vec<(u32, u32)>,
    pub steps: Vec<Step>,
}

impl Tape {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = vec![
            MAGIC, self.step_ms, self.start_s, self.ticks_per_usd, self.open, self.open_interest, self.long_short_ppm,
            self.entries.len() as u32, self.depth.len() as u32, self.interest.len() as u32, self.steps.len() as u32,
        ];
        w.extend(&self.entries);
        for (s, d) in &self.depth {
            w.push(*s);
            w.extend(d);
        }
        for (s, x) in &self.interest {
            w.extend([*s, *x]);
        }
        for s in &self.steps {
            w.extend([s.price, s.buy, s.sell]);
        }
        w.into_iter().flat_map(u32::to_le_bytes).collect()
    }

    pub fn parse(bytes: &[u8]) -> Option<Tape> {
        let mut it = bytes.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap()));
        let mut n = || it.next();
        if n()? != MAGIC {
            return None;
        }
        let mut t = Tape {
            step_ms: n()?, start_s: n()?, ticks_per_usd: n()?, open: n()?, open_interest: n()?, long_short_ppm: n()?,
            ..Tape::default()
        };
        let (e, d, i, s) = (n()?, n()?, n()?, n()?);
        for _ in 0..e {
            t.entries.push(n()?);
        }
        for _ in 0..d {
            let step = n()?;
            let mut row = [0; LADDER.len()];
            for x in &mut row {
                *x = n()?;
            }
            t.depth.push((step, row));
        }
        for _ in 0..i {
            t.interest.push((n()?, n()?));
        }
        for _ in 0..s {
            t.steps.push(Step { price: n()?, buy: n()?, sell: n()? });
        }
        Some(t)
    }
}
