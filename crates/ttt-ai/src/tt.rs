// SPDX-License-Identifier: GPL-3.0-only
//! Fixed-size Zobrist Transposition Table with depth + generation replacement.

use std::cell::RefCell;

use crate::fast_board::FastMove;

pub const BOUND_EMPTY: u8 = 0;
pub const BOUND_EXACT: u8 = 1;
pub const BOUND_LOWER: u8 = 2;
pub const BOUND_UPPER: u8 = 3;

/// Compact 12-byte transposition table entry.
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
pub struct TtEntry {
    pub key_hi: u32,
    pub score: i32,
    pub depth: u8,
    pub bound: u8,
    pub best_move: u8,
    pub age: u8,
}

/// Fixed-capacity power-of-two Zobrist Transposition Table.
pub struct TranspositionTable {
    entries: Vec<TtEntry>,
    mask: usize,
    age: u8,
}

impl TranspositionTable {
    /// Allocate a transposition table targeting approximately `hash_mb` megabytes (`1..=512`).
    pub fn new_mb(hash_mb: usize) -> Self {
        let clamped_mb = hash_mb.clamp(1, 512);
        let bytes = clamped_mb.saturating_mul(1024 * 1024);
        let entry_size = std::mem::size_of::<TtEntry>().max(1);
        let max_entries = (bytes / entry_size).max(1024);
        // Largest power of two <= max_entries.
        let cap = (max_entries.next_power_of_two() >> 1).max(1024);
        Self::with_capacity_pow2(cap)
    }

    /// Allocate a small table with an exact power-of-two entry count (minimum 1024).
    pub fn with_capacity_pow2(cap: usize) -> Self {
        let size = cap.max(1024).next_power_of_two();
        Self {
            entries: vec![TtEntry::default(); size],
            mask: size - 1,
            age: 1,
        }
    }

    /// Resize table only if requested MB differs significantly from current capacity.
    pub fn ensure_mb(&mut self, hash_mb: usize) {
        let clamped_mb = hash_mb.clamp(1, 512);
        let bytes = clamped_mb.saturating_mul(1024 * 1024);
        let entry_size = std::mem::size_of::<TtEntry>().max(1);
        let target_cap = ((bytes / entry_size).max(1024).next_power_of_two() >> 1).max(1024);
        if self.entries.len() != target_cap {
            *self = Self::with_capacity_pow2(target_cap);
        }
    }

    /// Start a new isolated search generation in O(1) without clearing memory.
    /// Entries from previous generations are ignored on probe and freely overwritten.
    #[inline]
    pub fn new_search(&mut self) {
        self.age = self.age.wrapping_add(1);
        if self.age == 0 {
            self.clear();
        }
    }

    /// Hard clear all slots (called on `tti_newgame` or generation wraparound).
    pub fn clear(&mut self) {
        self.entries.fill(TtEntry::default());
        self.age = 1;
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Probe the transposition table for `key` within the current search generation.
    #[inline]
    pub fn probe(&self, key: u64) -> Option<TtEntry> {
        let idx = (key as usize) & self.mask;
        let entry = self.entries[idx];
        let key_hi = (key >> 32) as u32;
        if entry.bound != BOUND_EMPTY && entry.age == self.age && entry.key_hi == key_hi {
            Some(entry)
        } else {
            None
        }
    }

    /// Store a search result using generation + depth-preferred replacement.
    #[inline]
    pub fn store(&mut self, key: u64, depth: u8, bound: u8, score: i32, best_move: FastMove) {
        let idx = (key as usize) & self.mask;
        let key_hi = (key >> 32) as u32;
        let existing = self.entries[idx];

        let should_replace = existing.bound == BOUND_EMPTY
            || existing.age != self.age
            || (existing.key_hi == key_hi && depth >= existing.depth)
            || depth >= existing.depth;

        if should_replace {
            let keep_move =
                if best_move.is_none() && existing.age == self.age && existing.key_hi == key_hi {
                    existing.best_move
                } else {
                    best_move.0
                };

            self.entries[idx] = TtEntry {
                key_hi,
                score,
                depth,
                bound,
                best_move: keep_move,
                age: self.age,
            };
        }
    }

    /// Estimate table occupancy in permille (`0..=1000`) by sampling the first 1000 slots.
    pub fn hashfull_permille(&self) -> u16 {
        let sample = self.entries.len().min(1000);
        if sample == 0 {
            return 0;
        }
        let filled = self.entries[..sample]
            .iter()
            .filter(|e| e.bound != BOUND_EMPTY && e.age == self.age)
            .count();
        ((filled * 1000) / sample) as u16
    }
}

thread_local! {
    /// Reusable per-thread transposition table to eliminate repeated multi-MB allocations
    /// across consecutive `choose_move` / `analyze_multipv` calls.
    static TLS_TT: RefCell<TranspositionTable> =
        RefCell::new(TranspositionTable::with_capacity_pow2(1 << 18)); // ~3 MB initial
}

/// Borrow the thread-local reusable transposition table, ensuring at least `target_mb`
/// (capped to avoid unnecessary allocation on shallow searches).
pub fn with_tls_tt<R>(target_mb: usize, f: impl FnOnce(&mut TranspositionTable) -> R) -> R {
    TLS_TT.with(|cell| {
        let mut tt = cell.borrow_mut();
        if target_mb > 0 {
            let clamped = target_mb.clamp(1, 64);
            let bytes = clamped * 1024 * 1024;
            let entry_size = std::mem::size_of::<TtEntry>().max(1);
            let wanted = ((bytes / entry_size).max(1024).next_power_of_two() >> 1).max(1024);
            if tt.entries.len() < wanted {
                *tt = TranspositionTable::with_capacity_pow2(wanted);
            }
        }
        f(&mut tt)
    })
}
