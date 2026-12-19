# Changelog

All notable changes to **Triple Triad TUI (TTT)** will be documented in this file.

## [1.4.0] - 2026-12-19

### Added
- **Tactical move preview**: preview rule triggers and card flips before committing a move, with a live evaluation bar that respects hidden-information boundaries.
- **SeeD 16-player knockout cup**: play a local single-player tournament with a progression bracket and simulated NPC match results.
- **Card Chronicle Hall**: browse card ownership and transfer histories with sorting and rare-card timelines.

### Changed
- Workspace version bumped to `1.4.0`.

## [1.3.0] - 2026-12-19

### Added
- **Core NPC portraits**: 18 original `24×30` pixel portraits for key FFVIII characters and card players, shown in career dossiers and dedicated Pixel Gallery tabs.
- **DMCA original-art fallback**: five original assets (world map plus four badge-card categories) activate with `--original-art-only`; the strip verification preserves all 36 original assets and removes 111 adapted assets from the fallback set.
- **Asset gallery and localization**: portrait and fallback-art tabs, plus the completed four-locale key set for Wave 8 features.

### Changed
- Workspace version bumped to `1.3.0`.

### Fixed
- **CC Group localization**: corrected all eight CC Group titles in all four locales and fixed the raw `former_king_clue` key leaking into Dr. Kadowaki's dossier.

## [1.2.0] - 2026-12-18

### Added
- **SeeD draft expeditions**: draft a five-card deck from three-card offers, then face an eight-region gauntlet with card, rule-abolition, and honor rewards; includes Standard and Hardcore modes.
- **Balamb Garden Card Room exchanges**: trade surplus common-card copies for card-room rewards and equip five card backs (default, SeeD, Griever, Ragnarok, and Chocobo).
- **Replay Coach**: grade recorded moves for both players, show accuracy and score trends, and navigate turning points; includes the `ttt-engine coach <replay.json>` command.
- **Workshop puzzle verification**: run a saved workshop position through the AI and report win, draw, loss, or an unresolved result.
- **Bayesian parallel PIMC**: analyze closed-hand positions with belief-sampled determinizations across multiple worker threads while preserving `BotView` information isolation.
- **Four original card backs and localization**: add four new `.px v3` card-back assets and four-language strings for expeditions, exchanges, Replay Coach, and workshop verification.

### Changed
- Workspace version bumped to `1.2.0`.

## [1.1.1] - 2026-12-18

### Added
- **Sudden Death agreed draw**: after five consecutive tied Sudden Death rounds, players can agree to end the match in a draw without imposing an automatic round limit.

### Changed
- **FFVIII world map**: rebuilt the high-resolution map presentation with the moon inset, eight regional anchors and names, and the Lunar Base rules panel.

### Fixed
- **UI and localization regressions**: resolved five reported in-game UI issues and corrected their four-language text presentation, including the Balamb Card Queen attribution and wrapped description.

### Changed
- Workspace version bumped to `1.1.1`.

## [1.1.0] - 2026-12-18

### Added
- **Advanced core (`ttt-core`)**: puzzle workshop model (`workshop.rs`: 3×3 board/elements/hand/rules editing, 40-step undo, lossless `TTPos` import/export, cloning the 32 official puzzles, validation); deterministic daily challenge (`daily.rs`: `YYYYMMDD`-seeded rules/elements/decks, bronze/silver/gold goals and local history); and 27 FFVIII-flavoured achievements with hall-of-honour evaluation.
- **Engine Arena & Meta Stats (`ttt-ai`)**: `arena.rs` for mirrored built-in vs external TTI subprocess matches (W/D/L, Elo difference, JSON reports); `meta_stats.rs` for deterministic 110-card static and self-play strength rankings and recommended 5-card deck across rule presets.
- **`ttt-engine` CLI subcommands**: `solve`, `analyze`, `legal`, `arena`, `meta-stats`, `help`, and `version` (with `--json`); no arguments or `tti` still enters the original TTI v1 stdio protocol.
- **Zero-dependency Python TTI reference bot**: `tools/sample_tti_bot.py` implements the minimal TTI v1 protocol with `--self-test`, mountable via `ttt --engine-p2 "python tools/sample_tti_bot.py"`.
- **Localization & validation**: four-language strings for Gallery, Workshop, Daily Challenge, Achievements, Arena and Meta Stats UI (553 keys × 4 locales; 221 UI keys across 16 namespaces); `tools/validate_data.py` validates the expanded catalog.

### Changed
- Workspace version bumped to `1.1.0`.

## [1.0.1] - 2026-12-17

### Fixed
- **Tutorial crash on card play (`ttt`)**: hardened tutorial state transitions in `ttt-core` and `ttt-tui`; all 5 Balamb Garden lessons complete without crashing and are covered by end-to-end UI regression tests.
- **110-card Pixel Gallery (`ttt --preview`)**: rebuilt on canonical card data — corrected gallery title, smooth left-list scrolling with page indicator, and real four-language names, levels, four-way ranks and element badges (no more placeholder `Lv1 5-5-5-5` stats).
- **App-wide list, mouse and text polish (`ttt`)**: fixed long-list scrolling, cursor bounds, mouse hit mapping, CJK truncation and focus handling across Career (176 NPCs), Endgame Puzzles (32 stages), Replays, Binder and World Map screens.

## [1.0.0] - 2026-12-17

### Added
- **PS1 Canonical Rules Core (`ttt-core`)**: 1999 PS1 `SLUS-008.92` byte-verified rules (`RuleProfile::Ps1Canonical` + optional `ModernStrict`), 110 canonical cards, 8 regions, 26 sublocations, 176 canonical NPCs, 4-language (`zh-CN`/`zh-TW`/`en`/`ja`) localization, strict `BotView` information isolation, `TTPos` position notation, `ReplayRecord`, 32 curated endgame puzzles, and 5 Balamb Garden interactive tutorial lessons.
- **Standalone AI & Solver Engine (`ttt-ai` / `ttt-engine`)**: Compact `FastState` verified by 600-game differential tests against `ttt-core`, Negamax/PVS + Alpha-Beta + Zobrist TT exact solver, Sudden Death carryover evaluation, Multi-PV, strict `&BotView` CVaR-aware PIMC/IS-MCTS for closed hands, and `TTI v1` stdio protocol.
- **Native Rust TUI (`ttt`)**: `Ratatui 0.30` interface with 7 terminal themes (`ff8-classic` default using PS1 `POLY_G4` hardware card gradients), non-blocking frame-driven directional flip & wave Combo animations, Quick Match, Local 2P with privacy curtain, standalone Career & 8-Region HD pixel world map, 110-card Collection Binder (`32×40` hero showcase), atomic save/settings/replays storage, 5-lesson Tutorial UI, 32-stage Endgame Puzzles UI, Replay & Multi-PV Analysis UI, `--engine-p2` TTI hosting, multi-protocol keyboard/mouse/Xbox/PS/Switch/HID gamepad support (`gilrs` + Windows `winmm.dll`), and DECSET 1004 focus isolation.
- **Full 110-Card `.px v3` Pixel Asset Catalog**: All 110 cards (`32×40` detail + `16×20` board, transparent dynamic blue/red gradient compositing), HD pixel world map (`160×90` + `96×54`), original card back, 8 element badges, `MANIFEST.toml` provenance registry, and automated DMCA strip dry-run gatekeeper.
- **Cross-Platform CI & Release Workflows**: GitHub Actions pipelines for Windows, Linux, and macOS binaries with SHA-256 checksums.
