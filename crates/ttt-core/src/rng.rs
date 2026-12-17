// SPDX-License-Identifier: GPL-3.0-only
//! Deterministic `Mulberry32` PRNG for zero-I/O reproducible match execution.

use serde::{Deserialize, Serialize};

/// Deterministic 32-bit `Mulberry32` pseudo-random number generator.
///
/// Matches the clean cross-platform design used in QBT so seeded matches,
/// Elemental tile rolls, Random hand draws, and replays are 100% reproducible
/// across Windows, Linux, and macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    /// Create a new generator initialized with `seed`.
    #[inline]
    pub const fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// Inspect the internal 32-bit state (for serialization/debugging only;
    /// MUST NEVER be exposed inside `BotView`).
    #[inline]
    pub const fn state(self) -> u32 {
        self.state
    }

    /// Advance the generator and return the next 32-bit pseudo-random integer.
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut z = self.state.wrapping_add(0x6D2B_79F5);
        self.state = z;
        z = (z ^ (z >> 15)).wrapping_mul(z | 1);
        z ^= z.wrapping_add((z ^ (z >> 7)).wrapping_mul(z | 61));
        z ^ (z >> 14)
    }

    /// Return the next 64-bit pseudo-random integer composed from two `next_u32` calls.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let lo = u64::from(self.next_u32());
        let hi = u64::from(self.next_u32());
        (hi << 32) | lo
    }

    /// Return a uniformly distributed integer in `0..bound` without modulo bias.
    ///
    /// # Panics
    /// Panics if `bound == 0`.
    #[inline]
    pub fn gen_range_u32(&mut self, bound: u32) -> u32 {
        assert!(bound > 0, "Mulberry32::gen_range_u32 bound must be > 0");
        let zone = u32::MAX - (u32::MAX % bound);
        loop {
            let v = self.next_u32();
            if v < zone {
                return v % bound;
            }
        }
    }

    /// Return a uniformly distributed `usize` in `0..bound`.
    ///
    /// # Panics
    /// Panics if `bound == 0` or `bound > u32::MAX as usize`.
    #[inline]
    pub fn gen_range_usize(&mut self, bound: usize) -> usize {
        assert!(bound > 0, "Mulberry32::gen_range_usize bound must be > 0");
        let bound_u32 = u32::try_from(bound).expect("bound exceeds u32::MAX");
        self.gen_range_u32(bound_u32) as usize
    }

    /// Return a uniform boolean (50% / 50%).
    #[inline]
    pub fn next_bool(&mut self) -> bool {
        (self.next_u32() & 1) == 1
    }

    /// In-place Fisher-Yates shuffle.
    pub fn shuffle<T>(&mut self, slice: &mut [T]) {
        if slice.len() <= 1 {
            return;
        }
        for i in (1..slice.len()).rev() {
            let j = self.gen_range_usize(i + 1);
            slice.swap(i, j);
        }
    }
}
