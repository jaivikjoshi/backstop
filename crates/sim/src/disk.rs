//! A disk that lies the way real ones do: writes sit in a cache until synced, and a crash keeps an
//! arbitrary prefix of the cache, sometimes with garbage in it.

use backstop_core::rng::Rng;

#[derive(Default)]
pub struct Disk {
    synced: Vec<u8>,
    cache: Vec<u8>,
}

impl Disk {
    pub fn write(&mut self, bytes: &[u8]) {
        self.cache.extend_from_slice(bytes);
    }
    pub fn sync(&mut self) {
        self.synced.append(&mut self.cache);
    }
    /// Power loss. Returns what a restart would read back.
    pub fn crash(&mut self, rng: &mut Rng) -> &[u8] {
        let keep = rng.below(self.cache.len() as u64 + 1) as usize;
        self.cache.truncate(keep);
        if keep > 0 && rng.chance(1, 2) {
            for _ in 0..rng.range(1, 4) {
                let i = rng.below(keep as u64) as usize;
                self.cache[i] ^= 1 << rng.below(8);
            }
        }
        if rng.chance(1, 4) {
            self.cache.extend((0..rng.range(1, 40)).map(|_| rng.next() as u8));
        }
        self.sync();
        &self.synced
    }
    /// Recovery truncates the log to its last good byte before writing again.
    pub fn truncate(&mut self, len: usize) {
        self.synced.truncate(len);
    }
}
