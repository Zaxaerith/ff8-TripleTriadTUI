// SPDX-License-Identifier: GPL-3.0-only
//! Independent Triple Triad AI & exact endgame solver engine (`ttt-ai` / `ttt-engine`).
//!
//! Strictly preserves Contract 7 frozen cross-crate public types & signatures while
//! enforcing `BotView` information isolation (zero access to hidden hands or match RNG)
//! and zero terminal/TUI dependencies.

pub mod arena;
pub mod belief;
pub mod coach;
pub mod eval;
pub mod fast_board;
pub mod meta_stats;
pub mod search;
pub mod tt;
pub mod tti;

pub use arena::{
    ArenaConfig, ArenaError, ArenaParticipant, ArenaReport, elo_confidence_interval,
    estimate_elo_diff, run_arena, split_command_line,
};
pub use coach::{
    CoachConfig, CoachPlyAnalysis, CoachSideSummary, CoachSkippedPly, MoveGrade, PuzzleVerdict,
    PuzzleVerificationReport, ReplayCoachReport, analyze_replay, verify_puzzle,
};
pub use meta_stats::{
    CardSimStat, CardStaticProfile, LevelRanking, LevelTopCard, MetaRulePreset, MetaStatsConfig,
    MetaStatsReport, RecommendedDeck, arena_report_json, meta_stats_json, run_meta_stats,
    static_analysis, static_card_profile,
};

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use ttt_core::{BotView, CardCatalog, MoveAction, Mulberry32, Owner, RuleProfile};

use crate::belief::solve_closed_belief;
use crate::eval::{eval_novice_1ply, score_to_card_diff, score_to_wdl_permille};
use crate::fast_board::{FastCatalog, FastMove, FastState};
use crate::search::{CompleteSearchParams, search_complete_info};
use crate::tt::{TranspositionTable, with_tls_tt};

pub const ENGINE_NAME: &str = "ttt-engine";
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Embedded canonical 110-card FFVIII catalog (`assets/data/cards.v1.json`).
const EMBEDDED_CARDS_JSON: &str = include_str!("../../../assets/data/cards.v1.json");
static CANONICAL_CATALOG: OnceLock<CardCatalog> = OnceLock::new();

/// Load the embedded canonical 110-card `CardCatalog` (parsed once, zero runtime disk I/O).
pub fn canonical_catalog() -> &'static CardCatalog {
    CANONICAL_CATALOG.get_or_init(|| {
        CardCatalog::from_json_str(EMBEDDED_CARDS_JSON)
            .expect("embedded assets/data/cards.v1.json must be valid")
    })
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct EngineDescriptor {
    pub name: &'static str,
    pub version: &'static str,
    pub default_profile: RuleProfile,
}

pub fn engine_descriptor_json() -> String {
    let desc = EngineDescriptor {
        name: ENGINE_NAME,
        version: ENGINE_VERSION,
        default_profile: RuleProfile::Ps1Canonical,
    };
    serde_json::to_string(&desc).unwrap_or_else(|_| "{}".to_string())
}

/// Five canonical AI difficulty tiers (`docs/07-ai-engine-and-tti.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiDifficulty {
    Novice,
    Tactician,
    #[default]
    SeeD,
    CcMaster,
    Grandmaster,
}

impl AiDifficulty {
    pub const ALL: [Self; 5] = [
        Self::Novice,
        Self::Tactician,
        Self::SeeD,
        Self::CcMaster,
        Self::Grandmaster,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::Novice => "novice",
            Self::Tactician => "tactician",
            Self::SeeD => "seed",
            Self::CcMaster => "cc_master",
            Self::Grandmaster => "grandmaster",
        }
    }
}

/// Utility optimization objective aligned with active trade rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalMode {
    #[default]
    WinOnly,
    MaxDiff,
    DirectSafe,
}

/// Search budget & behavioral configuration passed to `choose_move` / `analyze_multipv`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchConfig {
    pub difficulty: AiDifficulty,
    pub goal: GoalMode,
    pub seed: u32,
    pub movetime_ms: Option<u64>,
    pub max_depth: Option<u8>,
    pub max_nodes: Option<u64>,
    pub multipv: usize,
    pub determinizations: usize,
    pub risk_aversion: u8,
    pub hash_mb: usize,
    #[serde(default = "default_threads")]
    pub threads: usize,
    pub exact_solve: bool,
}

const fn default_threads() -> usize {
    1
}

impl SearchConfig {
    pub fn for_difficulty(difficulty: AiDifficulty, seed: u32) -> Self {
        match difficulty {
            AiDifficulty::Novice => Self {
                difficulty,
                goal: GoalMode::WinOnly,
                seed,
                movetime_ms: Some(15),
                max_depth: Some(1),
                max_nodes: Some(500),
                multipv: 1,
                determinizations: 4,
                risk_aversion: 0,
                hash_mb: 4,
                threads: 1,
                exact_solve: false,
            },
            AiDifficulty::Tactician => Self {
                difficulty,
                goal: GoalMode::WinOnly,
                seed,
                movetime_ms: Some(30),
                max_depth: Some(2),
                max_nodes: Some(5_000),
                multipv: 1,
                determinizations: 8,
                risk_aversion: 10,
                hash_mb: 8,
                threads: 1,
                exact_solve: false,
            },
            AiDifficulty::SeeD => Self {
                difficulty,
                goal: GoalMode::WinOnly,
                seed,
                movetime_ms: Some(100),
                max_depth: Some(4),
                max_nodes: None,
                multipv: 1,
                determinizations: 16,
                risk_aversion: 20,
                hash_mb: 16,
                threads: 1,
                exact_solve: false,
            },
            AiDifficulty::CcMaster => Self {
                difficulty,
                goal: GoalMode::MaxDiff,
                seed,
                movetime_ms: Some(220),
                max_depth: Some(6),
                max_nodes: None,
                multipv: 1,
                determinizations: 48,
                risk_aversion: 30,
                hash_mb: 32,
                threads: 1,
                exact_solve: false,
            },
            AiDifficulty::Grandmaster => Self {
                difficulty,
                goal: GoalMode::MaxDiff,
                seed,
                movetime_ms: Some(600),
                max_depth: None,
                max_nodes: None,
                multipv: 1,
                determinizations: 96,
                risk_aversion: 35,
                hash_mb: 32,
                threads: 1,
                exact_solve: true,
            },
        }
    }
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self::for_difficulty(AiDifficulty::SeeD, 1)
    }
}

/// One ranked Principal Variation line returned by search / Multi-PV analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiPvEntry {
    pub rank: usize,
    pub best_move: MoveAction,
    /// Expected or exact net card differential (`my_score - opp_score`, `-8.0..=+8.0`).
    pub score_diff: f32,
    /// Permille win / draw / loss probabilities summing to `1000`.
    pub wdl_permille: [u16; 3],
    pub depth: u8,
    pub exact: bool,
    pub pv: Vec<MoveAction>,
}

/// Complete structured output of an AI search on a strictly isolated `&BotView`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub best_move: Option<MoveAction>,
    pub lines: Vec<MultiPvEntry>,
    pub nodes: u64,
    pub elapsed_ms: u64,
    pub closed_worlds_sampled: usize,
}

/// Extended telemetry returned by internal engine entry points (used by TTI v1 `info` output).
#[derive(Debug, Clone)]
pub struct DetailedSearchResult {
    pub result: SearchResult,
    pub seldepth: u8,
    pub hashfull_permille: u16,
}

/// Novice 1-ply greedy search with optional deterministic ~25% suboptimal noise.
fn run_novice_search(
    view: &BotView,
    cat: &FastCatalog,
    config: &SearchConfig,
    apply_noise: bool,
) -> DetailedSearchResult {
    let start = Instant::now();
    let dummy_opp = vec![0u8; usize::from(view.opp_hand_count)];
    let root = FastState::from_bot_view_with_opp_hand(view, &dummy_opp);

    let mut buf = [FastMove::NONE; 45];
    let count = root.generate_moves(&mut buf);
    if count == 0 {
        return DetailedSearchResult {
            result: SearchResult {
                best_move: None,
                lines: Vec::new(),
                nodes: 0,
                elapsed_ms: 0,
                closed_worlds_sampled: 0,
            },
            seldepth: 0,
            hashfull_permille: 0,
        };
    }

    let hand_mask = root.hand_mask[usize::from(root.turn)];
    let mut scored: Vec<(MoveAction, i32)> = Vec::with_capacity(count);
    for &mv in &buf[..count] {
        let mut next = root;
        next.apply_move(mv, cat);
        let sc = -eval_novice_1ply(&next, cat);
        scored.push((mv.to_move_action(hand_mask), sc));
    }

    scored.sort_by_key(|a| std::cmp::Reverse(a.1));

    // Apply ~25% suboptimal noise for Novice gameplay (`choose_move`), while keeping
    // `analyze_multipv` purely deterministic.
    if apply_noise && scored.len() >= 2 {
        let mut rng = Mulberry32::new(
            config
                .seed
                .wrapping_add(u32::from(view.ply).wrapping_mul(0x9E37_79B9))
                ^ 0x0A0B_1C0E,
        );
        if rng.gen_range_u32(100) < 25 {
            let pool = scored.len().min(4);
            let pick = 1 + rng.gen_range_usize(pool - 1);
            scored.swap(0, pick);
        }
    }

    let num_pv = config.multipv.max(1).min(scored.len());
    let is_terminal = view.ply == 8;
    let lines: Vec<MultiPvEntry> = scored
        .into_iter()
        .take(num_pv)
        .enumerate()
        .map(|(idx, (mv, sc))| MultiPvEntry {
            rank: idx + 1,
            best_move: mv,
            score_diff: score_to_card_diff(sc, GoalMode::MaxDiff, is_terminal),
            wdl_permille: score_to_wdl_permille(sc, GoalMode::MaxDiff, is_terminal),
            depth: 1,
            exact: is_terminal,
            pv: vec![mv],
        })
        .collect();

    DetailedSearchResult {
        result: SearchResult {
            best_move: lines.first().map(|e| e.best_move),
            lines,
            nodes: count as u64,
            elapsed_ms: start.elapsed().as_millis() as u64,
            closed_worlds_sampled: 0,
        },
        seldepth: 1,
        hashfull_permille: 0,
    }
}

/// Unified internal search entry point supporting a caller-owned `TranspositionTable`
/// and external `stop_flag` (used by `choose_move`, `analyze_multipv`, and `tti::TtiSession`).
pub fn search_with_tt(
    view: &BotView,
    catalog: &CardCatalog,
    config: &SearchConfig,
    tt: &mut TranspositionTable,
    stop_flag: Option<Arc<AtomicBool>>,
    apply_novice_noise: bool,
) -> DetailedSearchResult {
    // Strictly refuse to search when it's not our side's turn or the round is over.
    if view.turn != view.side || view.ply >= 9 || view.my_hand.is_empty() {
        return DetailedSearchResult {
            result: SearchResult {
                best_move: None,
                lines: Vec::new(),
                nodes: 0,
                elapsed_ms: 0,
                closed_worlds_sampled: 0,
            },
            seldepth: 0,
            hashfull_permille: tt.hashfull_permille(),
        };
    }

    let cat = FastCatalog::from_catalog(catalog);

    // Novice tier: fast 1-ply greedy with optional suboptimal noise (unless exact_solve forced).
    if config.difficulty == AiDifficulty::Novice && !config.exact_solve {
        return run_novice_search(view, &cat, config, apply_novice_noise);
    }

    // Complete-information regime: Open active or all opponent cards are known (e.g. SD / 0 cards left).
    if let Some(root_state) = FastState::from_perfect_bot_view(view) {
        let remaining = 9u8.saturating_sub(view.ply);
        let default_depth = match config.difficulty {
            AiDifficulty::Novice => 1,
            AiDifficulty::Tactician => 2,
            AiDifficulty::SeeD => 4,
            AiDifficulty::CcMaster => 6,
            AiDifficulty::Grandmaster => remaining,
        };
        let eff_max_depth = if config.exact_solve {
            Some(remaining)
        } else {
            Some(
                config
                    .max_depth
                    .unwrap_or(default_depth)
                    .min(remaining)
                    .max(1),
            )
        };

        let params = CompleteSearchParams {
            goal: config.goal,
            movetime_ms: config.movetime_ms,
            max_depth: eff_max_depth,
            max_nodes: config.max_nodes,
            multipv: config.multipv.max(1),
            exact_solve: config.exact_solve,
        };

        let out = search_complete_info(&root_state, &cat, tt, &params, stop_flag);
        return DetailedSearchResult {
            result: SearchResult {
                best_move: out.lines.first().map(|e| e.best_move),
                lines: out.lines,
                nodes: out.nodes,
                elapsed_ms: out.elapsed_ms,
                closed_worlds_sampled: 0,
            },
            seldepth: out.seldepth,
            hashfull_permille: out.hashfull_permille,
        };
    }

    // Imperfect-information regime: non-Open Closed game with unknown opponent cards.
    let out = solve_closed_belief(view, &cat, tt, config, stop_flag);
    let seldepth = out.lines.first().map(|e| e.depth).unwrap_or(0);
    DetailedSearchResult {
        result: SearchResult {
            best_move: out.lines.first().map(|e| e.best_move),
            lines: out.lines,
            nodes: out.nodes,
            elapsed_ms: out.elapsed_ms,
            closed_worlds_sampled: out.worlds_sampled,
        },
        seldepth,
        hashfull_permille: out.hashfull_permille,
    }
}

/// Select a move strictly from observable `&BotView` information (Contract 7).
pub fn choose_move(view: &BotView, catalog: &CardCatalog, config: &SearchConfig) -> SearchResult {
    let target_mb = if view.ply >= 3 && !config.exact_solve {
        config.hash_mb.min(8)
    } else {
        config.hash_mb
    };
    with_tls_tt(target_mb, |tt| {
        search_with_tt(view, catalog, config, tt, None, true).result
    })
}

/// Analyze up to `config.multipv` ranked legal moves strictly from `&BotView` (Contract 7).
pub fn analyze_multipv(
    view: &BotView,
    catalog: &CardCatalog,
    config: &SearchConfig,
) -> SearchResult {
    let target_mb = if view.ply >= 3 && !config.exact_solve {
        config.hash_mb.min(8)
    } else {
        config.hash_mb
    };
    with_tls_tt(target_mb, |tt| {
        search_with_tt(view, catalog, config, tt, None, false).result
    })
}

/// Lightweight practice-overlay evaluation from the blue player's perspective.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionEvalSummary {
    /// Expected net card differential, positive when blue is ahead.
    pub player_score_diff: f32,
    /// Blue's win, draw and loss probabilities, summing to 1000.
    pub player_wdl_permille: [u16; 3],
    /// Recommended move for the current acting side.
    pub best_move: Option<MoveAction>,
    pub depth: u8,
    pub exact: bool,
    pub elapsed_ms: u64,
}

/// Evaluate a position using the current acting side's observable view.
/// The score and WDL are always returned from Owner::Player's perspective.
pub fn quick_position_eval(
    view: &BotView,
    catalog: &CardCatalog,
    movetime_ms: u64,
    threads: usize,
    seed: u32,
) -> PositionEvalSummary {
    if view.legal_moves().is_empty() {
        let diff = i32::from(view.score_player()) - i32::from(view.score_opponent());
        return PositionEvalSummary {
            player_score_diff: diff as f32,
            player_wdl_permille: score_to_wdl_permille(
                diff * eval::CARD_SCORE,
                GoalMode::MaxDiff,
                true,
            ),
            best_move: None,
            depth: 0,
            exact: true,
            elapsed_ms: 0,
        };
    }

    let start = Instant::now();
    let remaining = 9 - view.ply;
    let perfect_information = view.is_perfect_information();
    let mut config = SearchConfig::for_difficulty(AiDifficulty::SeeD, seed);
    config.goal = GoalMode::MaxDiff;
    config.movetime_ms = Some(movetime_ms);
    config.threads = threads.clamp(1, 16);
    config.hash_mb = 1;
    config.risk_aversion = 0;
    config.exact_solve = perfect_information && remaining <= 6;
    if !perfect_information {
        // Bound each PIMC world in the branching-heavy opening and increase
        // the sample count once the remaining tree is small.
        config.max_depth = Some(if remaining >= 6 { 2 } else { remaining.min(3) });
        config.determinizations = if remaining >= 6 { 4 } else { 8 };
    }

    let mut tt = TranspositionTable::new_mb(config.hash_mb);
    let result = search_with_tt(view, catalog, &config, &mut tt, None, false).result;
    let line = result
        .lines
        .first()
        .expect("legal position has a search result");
    let mut diff = line.score_diff;
    let mut wdl = line.wdl_permille;
    if view.turn == Owner::Opponent {
        diff = 0.0 - diff;
        wdl.swap(0, 2);
    }

    PositionEvalSummary {
        player_score_diff: diff,
        player_wdl_permille: wdl,
        best_move: Some(line.best_move),
        depth: line.depth,
        exact: line.exact || remaining == 1,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}
