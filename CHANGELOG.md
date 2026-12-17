# Changelog

All notable changes to **Triple Triad TUI (TTT)** will be documented in this file.

## [1.0.0] - 2026-12-17

### Added
- **PS1 Canonical Rules Core (`ttt-core`)**: 1999 PS1 `SLUS-008.92` byte-verified rules (`RuleProfile::Ps1Canonical` + optional `ModernStrict`), 110 canonical cards, 8 regions, 26 sublocations, 176 canonical NPCs, 4-language (`zh-CN`/`zh-TW`/`en`/`ja`) localization, strict `BotView` information isolation, `TTPos` position notation, `ReplayRecord`, 32 curated endgame puzzles, and 5 Balamb Garden interactive tutorial lessons.
- **Standalone AI & Solver Engine (`ttt-ai` / `ttt-engine`)**: Compact `FastState` verified by 600-game differential tests against `ttt-core`, Negamax/PVS + Alpha-Beta + Zobrist TT exact solver, Sudden Death carryover evaluation, Multi-PV, strict `&BotView` CVaR-aware PIMC/IS-MCTS for closed hands, and `TTI v1` stdio protocol.
- **Native Rust TUI (`ttt`)**: `Ratatui 0.30` interface with 7 terminal themes (`ff8-classic` default using PS1 `POLY_G4` hardware card gradients), non-blocking frame-driven directional flip & wave Combo animations, Quick Match, Local 2P with privacy curtain, standalone Career & 8-Region HD pixel world map, 110-card Collection Binder (`32×40` hero showcase), atomic save/settings/replays storage, 5-lesson Tutorial UI, 32-stage Endgame Puzzles UI, Replay & Multi-PV Analysis UI, `--engine-p2` TTI hosting, multi-protocol keyboard/mouse/Xbox/PS/Switch/HID gamepad support (`gilrs` + Windows `winmm.dll`), and DECSET 1004 focus isolation.
- **Full 110-Card `.px v3` Pixel Asset Catalog**: All 110 cards (`32×40` detail + `16×20` board, transparent dynamic blue/red gradient compositing), HD pixel world map (`160×90` + `96×54`), original card back, 8 element badges, `MANIFEST.toml` provenance registry, and automated DMCA strip dry-run gatekeeper.
- **Cross-Platform CI & Release Workflows**: GitHub Actions pipelines for Windows, Linux, and macOS binaries with SHA-256 checksums.
