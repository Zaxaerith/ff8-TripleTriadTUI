# Triple Triad TUI (TTT / 九宫幻卡 TUI)

**Triple Triad TUI (TTT)** is a native Rust terminal recreation of **Triple Triad** from the 1999 PlayStation 1 classic *Final Fantasy VIII* (`SLUS-008.92`), built as the sister project to [Queen's Blood TUI (QBT)](https://github.com/Zaxaerith/ff7-QueensBloodTUI).

It ships as standalone single-file portable binaries (**`ttt`** and zero-TUI-dependency **`ttt-engine`**) for Windows, Linux, and macOS.

## Highlights

- **1999 PS1 `SLUS-008.92` Canonical Rules (`RuleProfile::Ps1Canonical` default + optional `ModernStrict`)**:
  - Complete implementation of `Open`, `Same`, `Plus`, `Same Wall`, `Elemental` (9 independent 30% rolls, unclamped `0..=11` basic/combo arithmetic, raw ranks in Same/Plus), synchronous BFS `Combo`, `Sudden Death` (10-card carryover, elemental re-roll, alternating first player), `Random` (uniform over owned card IDs), and all 4 trade rules (`One`, `Diff`, `Direct` including 5-5 draws, `All`).
- **Standalone Career & 8-Region World Tour**:
  - All 110 canonical cards (77 common inventory + 33 unique worldwide rare singletons + `#47 PuPu`), 8 regions with authentic initial rules, **all 176 canonical FFVIII NPC entries** across 26 sublocations, regional rule mixing/spreading/abolition, Balamb rule resetter, trade rule degeneration straight to `One`, the 5-card **Queen of Cards** questline + Dollet recovery, **CC Group** 8-member ladder + Disc-4 Ragnarok rare-card recovery, Caraway's `Ifrit ↔ Rinoa` event, and GF/Boss Trials.
- **Interactive Balamb Garden 5-Lesson Tutorial, 32 Endgame Puzzles & Replay Multi-PV Analysis**:
  - Step-by-step guided lessons, 32 mathematically verified `TTPos` endgame puzzles across all rules, and automatic match replay archiving with live Top-5 Multi-PV AI evaluation and OSC 52 `TTPos` copy.
- **TrueColor Halfblock `.px v3` Pixel Art & 7 Terminal Themes**:
  - Single-file dual-resolution `4:5` portrait sprites (`32×40` detail + `16×20` board, up to 24 colors) with live transparent compositing onto authentic PS1 `POLY_G4` Blue/Red vertical gradients, high-resolution pixel world map (`160×90` / `96×54`), automatic Unicode fallback on `80×24` terminals, external `--assets-dir` & `Ctrl+R` hot-reload, and 7 terminal themes defaulting to **`ff8-classic`** (`ff8-classic`, `balamb-garden`, `deling-night`, `esthar-crystal`, `lunar-cry`, `amber`, `mono`).
- **Multi-Protocol Input & Four Languages**:
  - Keyboard, mouse, Xbox/PlayStation/Switch/HID gamepads (`gilrs` + zero-dependency Windows `winmm.dll`), live dynamic device prompts, DECSET 1004 terminal focus isolation, and 4 languages (`zh-CN` / `zh-TW` / `en` / `ja`).
- **Independent `ttt-engine` & TTI v1 Protocol**:
  - Zero-TUI-dependency solver (`FastState` + Negamax/PVS + Alpha-Beta + Zobrist TT + exact endgame solving + Multi-PV; strict `&BotView` non-cheat belief-sampled PIMC / IS-MCTS with CVaR risk awareness for closed hands) with a UCI-style `TTI v1` stdio interface and `--engine-p2` external engine hosting.

## Build & Run

```powershell
cargo build --release -p ttt-ai --bin ttt-engine
cargo build --release -p ttt-tui --bin ttt
```

Useful `ttt` flags:
- `ttt --lang <zh-CN|zh-TW|en|ja>` — choose interface language
- `ttt --theme <ff8-classic|balamb-garden|deling-night|esthar-crystal|lunar-cry|amber|mono>` — choose terminal theme
- `ttt --engine-p2 "<command>"` — host an external TTI v1 engine (e.g., `ttt --engine-p2 "target/release/ttt-engine"`)
- `ttt --assets-dir <dir>` — override `.px v3` sprites at runtime (`Ctrl+R` hot-reloads)
- `ttt --data-dir <dir>` — override local save/settings/replays directory

## Verification Gates

```powershell
python tools/validate_data.py
python tools/sprite_qa.py --check
python tools/public_source_check.py --check-dmca-strip
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## License & Disclaimer

Original source code (`crates/**`, `tools/**`), documentation, and assets marked `source: original-ttt` are licensed under **GNU General Public License v3.0 only (`GPL-3.0-only`)**; see [LICENSE](LICENSE) and [NOTICE](NOTICE).

Triple Triad TUI is an unofficial, non-commercial fan project not affiliated with or endorsed by Square Enix Co., Ltd. or DeNA Co., Ltd. Character/monster names, trademarks, and adapted pixel grids marked `source: adapted-ffrk` or `source: adapted-ff8-ps1` are **not** licensed under GPL-3.0-only and remain the property of their respective rights holders; they are isolated in `assets/MANIFEST.toml` for immediate removal/replacement upon rights-holder request.
