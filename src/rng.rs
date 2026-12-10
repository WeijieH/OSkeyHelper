//! A tiny random source for the engine's per-step jitter.
//!
//! Seeded from the OS once per thread — no external dependency, and nothing
//! here needs to be cryptographically strong: the jitter only has to look
//! irregular so a sequence does not fire at perfectly even intervals.

use std::cell::RefCell;
use std::time::{SystemTime, UNIX_EPOCH};

thread_local! {
    static RNG: RefCell<Rng> = RefCell::new(Rng::new());
}

struct Rng(u64);

impl Rng {
    fn new() -> Self {
        let mut seed = [0u8; 8];
        let seed = std::fs::File::open("/dev/urandom")
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut seed).map(|_| seed))
            .unwrap_or_else(|_| {
                let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
                (nanos as u64).to_le_bytes()
            });
        let mut rng = Self(u64::from_le_bytes(seed));
        rng.0 |= 1; // an all-zero state would pin xorshift to zero forever
        rng
    }

    /// xorshift64*, then mixed once more.
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in `[0, max)`; non-positive or non-finite `max` gives 0.
    fn uniform(&mut self, max: f64) -> f64 {
        if !max.is_finite() || max <= 0.0 {
            return 0.0;
        }
        (self.next_u64() as f64 / u64::MAX as f64) * max
    }
}

/// One fresh `uniform(0, max)` value per call. Every thread that asks seeds
/// itself from the OS, so consecutive triggers do not repeat a value.
pub fn uniform(max: f64) -> f64 {
    RNG.with(|rng| rng.borrow_mut().uniform(max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_within_the_bound_and_moves() {
        let samples: Vec<f64> = (0..200).map(|_| uniform(0.1)).collect();
        assert!(samples.iter().all(|&v| (0.0..0.1).contains(&v)), "{samples:?}");
        // A constant stream would mean the state got stuck; demand real spread.
        let spread = samples.iter().fold(f64::MIN, |a, &v| a.max(v)) - samples.iter().fold(f64::MAX, |a, &v| a.min(v));
        assert!(spread > 0.01, "jitter did not vary: {samples:?}");
    }

    #[test]
    fn degenerate_bounds_give_zero() {
        assert_eq!(uniform(0.0), 0.0);
        assert_eq!(uniform(-1.0), 0.0);
        assert_eq!(uniform(f64::NAN), 0.0);
    }
}