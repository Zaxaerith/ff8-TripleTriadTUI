// SPDX-License-Identifier: GPL-3.0-only
//! Terminal pixel graphics subsystem: `.px v3` single-file multi-resolution parser,
//! 24-bit TrueColor Halfblock renderer with live PS1 `POLY_G4` backdrop gradient compositing,
//! and priority-layered asset loader with `Ctrl+R` hot-reload.

pub mod halfblock;
pub mod px3;
pub mod sprite_loader;
