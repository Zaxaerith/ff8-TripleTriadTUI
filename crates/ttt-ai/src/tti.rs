// SPDX-License-Identifier: GPL-3.0-only
//! TTI v1 (Triple Triad Interface) line-delimited UTF-8 stdio protocol parser,
//! command dispatcher, and formatter (`docs/07-ai-engine-and-tti.md` Section 7).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ttt_core::{
    BotView, CardCatalog, MoveAction, Mulberry32, OpponentPoolPrior, Owner, RuleFlags, TTPos,
    TTPosHandCard, resolve_placement,
};

use crate::belief::sample_opponent_hand;
use crate::eval::{eval_heuristic, eval_sudden_death_carryover, score_to_card_diff};
use crate::fast_board::{FastCatalog, FastState};
use crate::tt::TranspositionTable;
use crate::{AiDifficulty, ENGINE_NAME, ENGINE_VERSION, GoalMode, SearchConfig, search_with_tt};

/// Action returned by `TtiSession::handle_line`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtiAction {
    Continue,
    Quit,
}

/// Format a `MoveAction` as `<hand_slot>@<cell>` (e.g. `3@4`).
#[inline]
pub fn format_move(mv: MoveAction) -> String {
    format!("{}@{}", mv.hand_slot, mv.cell)
}

/// Parse `<hand_slot>@<cell>` into a `MoveAction`.
pub fn parse_move(token: &str) -> Result<MoveAction, String> {
    let (slot_s, cell_s) = token
        .split_once('@')
        .ok_or_else(|| format!("invalid move token '{token}' (expected <slot>@<cell>)"))?;
    let hand_slot: u8 = slot_s
        .parse()
        .map_err(|_| format!("invalid hand_slot in '{token}'"))?;
    let cell: u8 = cell_s
        .parse()
        .map_err(|_| format!("invalid cell in '{token}'"))?;
    if hand_slot >= 5 || cell >= 9 {
        return Err(format!(
            "move '{token}' out of range (slot 0..5, cell 0..9)"
        ));
    }
    Ok(MoveAction { hand_slot, cell })
}

/// Stateful TTI v1 engine session (testable in-process and driven by `ttt-engine` stdio).
pub struct TtiSession {
    catalog: CardCatalog,
    fast_catalog: FastCatalog,
    tt: TranspositionTable,
    current_view: Option<BotView>,
    stop_flag: Arc<AtomicBool>,

    // Configurable TTI v1 options.
    hash_mb: usize,
    threads: usize,
    multipv: usize,
    determinizations: usize,
    risk_aversion: u8,
    goal_mode: GoalMode,
    search_counter: u32,
}

impl TtiSession {
    /// Create a new TTI v1 session backed by `catalog` (typically `canonical_catalog()`).
    pub fn new(catalog: CardCatalog, stop_flag: Arc<AtomicBool>) -> Self {
        let fast_catalog = FastCatalog::from_catalog(&catalog);
        Self {
            catalog,
            fast_catalog,
            tt: TranspositionTable::new_mb(32),
            current_view: None,
            stop_flag,
            hash_mb: 32,
            threads: 1,
            multipv: 1,
            determinizations: 48,
            risk_aversion: 25,
            goal_mode: GoalMode::WinOnly,
            search_counter: 1,
        }
    }

    /// Create a session using a smaller initial TT (handy for lightweight unit tests).
    pub fn with_hash_mb(catalog: CardCatalog, hash_mb: usize, stop_flag: Arc<AtomicBool>) -> Self {
        let clamped = hash_mb.clamp(1, 512);
        let fast_catalog = FastCatalog::from_catalog(&catalog);
        Self {
            catalog,
            fast_catalog,
            tt: TranspositionTable::new_mb(clamped),
            current_view: None,
            stop_flag,
            hash_mb: clamped,
            threads: 1,
            multipv: 1,
            determinizations: 48,
            risk_aversion: 25,
            goal_mode: GoalMode::WinOnly,
            search_counter: 1,
        }
    }

    /// Access the currently loaded isolated `BotView` (if any).
    pub fn current_view(&self) -> Option<&BotView> {
        self.current_view.as_ref()
    }

    /// Process a single TTI v1 command line, returning response lines and whether to continue or quit.
    pub fn handle_line(&mut self, line: &str) -> (Vec<String>, TtiAction) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return (Vec::new(), TtiAction::Continue);
        }

        let mut parts = trimmed.split_whitespace();
        let cmd = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();

        match cmd {
            "tti" => (self.cmd_tti(), TtiAction::Continue),
            "isready" => (vec!["readyok".to_owned()], TtiAction::Continue),
            "tti_newgame" => {
                self.tt.clear();
                self.current_view = None;
                (Vec::new(), TtiAction::Continue)
            }
            "setoption" => (self.cmd_setoption(&rest), TtiAction::Continue),
            "position" => (self.cmd_position(&rest), TtiAction::Continue),
            "legal" => (self.cmd_legal(), TtiAction::Continue),
            "go" => (self.cmd_go(&rest), TtiAction::Continue),
            "eval" => (self.cmd_eval(), TtiAction::Continue),
            "stop" => {
                self.stop_flag.store(true, Ordering::Relaxed);
                (Vec::new(), TtiAction::Continue)
            }
            "quit" => {
                self.stop_flag.store(true, Ordering::Relaxed);
                (Vec::new(), TtiAction::Quit)
            }
            other => (
                vec![format!("info string unknown command '{other}'")],
                TtiAction::Continue,
            ),
        }
    }

    fn cmd_tti(&self) -> Vec<String> {
        vec![
            format!("id name {} {}", ENGINE_NAME, ENGINE_VERSION),
            "id author Triple Triad TUI Contributors".to_owned(),
            "option name Hash type spin default 32 min 1 max 512".to_owned(),
            "option name Threads type spin default 1 min 1 max 16".to_owned(),
            "option name MultiPV type spin default 1 min 1 max 10".to_owned(),
            "option name Determinizations type spin default 48 min 4 max 512".to_owned(),
            "option name RiskAversion type spin default 25 min 0 max 100".to_owned(),
            "option name GoalMode type combo default win var win var diff var direct_safe"
                .to_owned(),
            "ttiok".to_owned(),
        ]
    }

    fn cmd_setoption(&mut self, args: &[&str]) -> Vec<String> {
        // Expected: name <Name> value <Value>
        let Some(name_pos) = args.iter().position(|&t| t.eq_ignore_ascii_case("name")) else {
            return vec!["info string error: setoption requires 'name <N> value <V>'".to_owned()];
        };
        let Some(val_pos) = args.iter().position(|&t| t.eq_ignore_ascii_case("value")) else {
            return vec!["info string error: setoption requires 'value <V>'".to_owned()];
        };
        if val_pos <= name_pos + 1 || val_pos + 1 >= args.len() {
            return vec!["info string error: malformed setoption syntax".to_owned()];
        }

        let name = args[name_pos + 1..val_pos].join(" ").to_ascii_lowercase();
        let value = args[val_pos + 1..].join(" ");

        match name.as_str() {
            "hash" => match value.parse::<usize>() {
                Ok(v) => {
                    self.hash_mb = v.clamp(1, 512);
                    self.tt.ensure_mb(self.hash_mb);
                    Vec::new()
                }
                Err(_) => vec![format!("info string error: invalid Hash value '{value}'")],
            },
            "threads" => match value.parse::<usize>() {
                Ok(v) => {
                    self.threads = v.clamp(1, 16);
                    Vec::new()
                }
                Err(_) => vec![format!(
                    "info string error: invalid Threads value '{value}'"
                )],
            },
            "multipv" => match value.parse::<usize>() {
                Ok(v) => {
                    self.multipv = v.clamp(1, 10);
                    Vec::new()
                }
                Err(_) => vec![format!(
                    "info string error: invalid MultiPV value '{value}'"
                )],
            },
            "determinizations" => match value.parse::<usize>() {
                Ok(v) => {
                    self.determinizations = v.clamp(4, 512);
                    Vec::new()
                }
                Err(_) => vec![format!(
                    "info string error: invalid Determinizations value '{value}'"
                )],
            },
            "riskaversion" => match value.parse::<u8>() {
                Ok(v) => {
                    self.risk_aversion = v.min(100);
                    Vec::new()
                }
                Err(_) => vec![format!(
                    "info string error: invalid RiskAversion value '{value}'"
                )],
            },
            "goalmode" => match value.to_ascii_lowercase().as_str() {
                "win" | "win_only" => {
                    self.goal_mode = GoalMode::WinOnly;
                    Vec::new()
                }
                "diff" | "max_diff" => {
                    self.goal_mode = GoalMode::MaxDiff;
                    Vec::new()
                }
                "direct_safe" | "direct" => {
                    self.goal_mode = GoalMode::DirectSafe;
                    Vec::new()
                }
                _ => vec![format!(
                    "info string error: invalid GoalMode '{value}' (expected win|diff|direct_safe)"
                )],
            },
            _ => vec![format!("info string warning: unknown option '{name}'")],
        }
    }

    fn cmd_position(&mut self, args: &[&str]) -> Vec<String> {
        if args.is_empty() || !args[0].eq_ignore_ascii_case("ttpos") {
            return vec![
                "info string error: expected 'position ttpos <ttpos> [pool <csv>] [moves <m>...]' "
                    .trim_end()
                    .to_owned(),
            ];
        }

        let rest = &args[1..];
        if rest.len() < 6 {
            return vec!["info string error: incomplete TTPos in position command".to_owned()];
        }

        // Accept both strict Contract 4 `<board>/<elems>` and spaced `<board> / <elems>` (docs/07).
        let (field0, next_idx) = if rest.len() >= 8 && rest[1] == "/" {
            (format!("{}/{}", rest[0], rest[2]), 3usize)
        } else {
            (rest[0].to_owned(), 1usize)
        };

        if rest.len() < next_idx + 5 {
            return vec!["info string error: incomplete TTPos fields".to_owned()];
        }

        let ttpos_str = format!(
            "{} {} {} {} {} {}",
            field0,
            rest[next_idx],
            rest[next_idx + 1],
            rest[next_idx + 2],
            rest[next_idx + 3],
            rest[next_idx + 4]
        );

        let mut ttpos = match TTPos::parse(&ttpos_str) {
            Ok(p) => p,
            Err(err) => return vec![format!("info string error: invalid ttpos: {err}")],
        };

        // Parse optional trailing clauses: `pool <lvl_csv>` and `moves <s@c ...>`.
        let mut cursor = next_idx + 5;
        let mut pool_prior: Option<OpponentPoolPrior> = None;
        let mut moves: Vec<MoveAction> = Vec::new();

        while cursor < rest.len() {
            match rest[cursor] {
                "pool" => {
                    cursor += 1;
                    if cursor >= rest.len() {
                        return vec!["info string error: 'pool' requires level list".to_owned()];
                    }
                    let mut levels = Vec::new();
                    for tok in rest[cursor].split(',') {
                        match tok.parse::<u8>() {
                            Ok(lvl) if (1..=10).contains(&lvl) => levels.push(lvl),
                            _ => {
                                return vec![format!(
                                    "info string error: invalid pool level '{tok}'"
                                )];
                            }
                        }
                    }
                    pool_prior = Some(OpponentPoolPrior {
                        allowed_levels: levels,
                        possible_rare_cards: Vec::new(),
                    });
                    cursor += 1;
                }
                "moves" => {
                    cursor += 1;
                    while cursor < rest.len() && rest[cursor] != "pool" {
                        match parse_move(rest[cursor]) {
                            Ok(mv) => moves.push(mv),
                            Err(err) => return vec![format!("info string error: {err}")],
                        }
                        cursor += 1;
                    }
                }
                unexpected => {
                    return vec![format!(
                        "info string error: unsupported position clause '{unexpected}'"
                    )];
                }
            }
        }

        // Protocol-level anti-cheat enforcement:
        // In non-Open Round 0 positions, the opponent's hidden hand MUST strictly use `?`!
        let is_open = ttpos.rules.has(RuleFlags::OPEN);
        if !is_open && ttpos.sudden_death_round == 0 {
            let hidden_side = if moves.is_empty() {
                ttpos.turn.flip()
            } else {
                // Determine final acting side after applying moves.
                let final_turn = if moves.len().is_multiple_of(2) {
                    ttpos.turn
                } else {
                    ttpos.turn.flip()
                };
                final_turn.flip()
            };
            let hidden_hand = match hidden_side {
                Owner::Player => &ttpos.player_hand,
                Owner::Opponent => &ttpos.opponent_hand,
            };
            if hidden_hand
                .iter()
                .any(|c| matches!(c, TTPosHandCard::Known { .. }))
            {
                return vec![
                    "info string error: non-Open round 0 position must mask hidden opponent hand with '?'"
                        .to_owned(),
                ];
            }
        }

        // Apply optional `moves` sequence.
        for mv in moves {
            if mv.cell >= 9 || ttpos.board[usize::from(mv.cell)].is_some() {
                return vec![format!(
                    "info string error: illegal move {} (cell occupied or invalid)",
                    format_move(mv)
                )];
            }
            let actor = ttpos.turn;
            let hand_mut = match actor {
                Owner::Player => &mut ttpos.player_hand,
                Owner::Opponent => &mut ttpos.opponent_hand,
            };
            let slot = usize::from(mv.hand_slot);
            if slot >= hand_mut.len() {
                return vec![format!(
                    "info string error: illegal move {} (slot out of range)",
                    format_move(mv)
                )];
            }
            let card_entry = hand_mut.remove(slot);
            let TTPosHandCard::Known {
                card_id,
                initial_owner,
            } = card_entry
            else {
                return vec![format!(
                    "info string error: cannot replay move {} from unknown '?' hand",
                    format_move(mv)
                )];
            };

            resolve_placement(
                &mut ttpos.board,
                &ttpos.cell_elements,
                ttpos.rules,
                ttpos.profile,
                actor,
                initial_owner,
                card_id,
                mv.cell,
                &self.catalog,
            );
            ttpos.turn = actor.flip();
        }

        let side = ttpos.turn;
        let mut view = match ttpos.to_bot_view(side) {
            Ok(v) => v,
            Err(err) => {
                return vec![format!(
                    "info string error: cannot construct BotView: {err}"
                )];
            }
        };
        view.opp_pool_prior = pool_prior;
        self.current_view = Some(view);
        Vec::new()
    }

    fn cmd_legal(&self) -> Vec<String> {
        let Some(view) = &self.current_view else {
            return vec!["legal none".to_owned()];
        };
        let moves = view.legal_moves();
        if moves.is_empty() {
            return vec!["legal none".to_owned()];
        }
        let formatted: Vec<String> = moves.into_iter().map(format_move).collect();
        vec![format!("legal {}", formatted.join(" "))]
    }

    fn cmd_go(&mut self, args: &[&str]) -> Vec<String> {
        let Some(view) = self.current_view.clone() else {
            return vec!["bestmove none".to_owned()];
        };

        self.stop_flag.store(false, Ordering::Relaxed);

        let mut movetime_ms: Option<u64> = None;
        let mut max_depth: Option<u8> = None;
        let mut max_nodes: Option<u64> = None;
        let mut multipv: usize = self.multipv;
        let mut exact_solve = false;

        let mut i = 0usize;
        while i < args.len() {
            match args[i] {
                "movetime" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                        movetime_ms = Some(v);
                        i += 2;
                    } else {
                        return vec!["info string error: invalid go movetime".to_owned()];
                    }
                }
                "depth" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u8>().ok()) {
                        max_depth = Some(v.max(1));
                        i += 2;
                    } else {
                        return vec!["info string error: invalid go depth".to_owned()];
                    }
                }
                "nodes" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                        max_nodes = Some(v.max(1));
                        i += 2;
                    } else {
                        return vec!["info string error: invalid go nodes".to_owned()];
                    }
                }
                "multipv" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                        multipv = v.clamp(1, 10);
                        i += 2;
                    } else {
                        return vec!["info string error: invalid go multipv".to_owned()];
                    }
                }
                "solve" => {
                    exact_solve = true;
                    i += 1;
                }
                unknown => {
                    return vec![format!(
                        "info string error: unknown go parameter '{unknown}'"
                    )];
                }
            }
        }

        // If no explicit budget was given, default to exact solve on <=6-ply perfect info or 500ms.
        if !exact_solve && movetime_ms.is_none() && max_depth.is_none() && max_nodes.is_none() {
            if view.is_perfect_information() && 9u8.saturating_sub(view.ply) <= 6 {
                exact_solve = true;
            } else {
                movetime_ms = Some(500);
            }
        }

        self.search_counter = self.search_counter.wrapping_add(1);
        let config = SearchConfig {
            difficulty: AiDifficulty::Grandmaster,
            goal: self.goal_mode,
            seed: self.search_counter,
            movetime_ms,
            max_depth,
            max_nodes,
            multipv,
            determinizations: self.determinizations,
            risk_aversion: self.risk_aversion,
            hash_mb: self.hash_mb,
            threads: self.threads,
            exact_solve,
        };

        let detailed = search_with_tt(
            &view,
            &self.catalog,
            &config,
            &mut self.tt,
            Some(self.stop_flag.clone()),
            false,
        );

        let res = detailed.result;
        let scaled_nodes = res.nodes.saturating_mul(1000);
        let nps = scaled_nodes
            .checked_div(res.elapsed_ms)
            .unwrap_or(scaled_nodes);

        let mut out = Vec::with_capacity(res.lines.len() + 1);
        for line in &res.lines {
            let exact_tok = if line.exact { " exact" } else { "" };
            let diff_str = if line.exact {
                let d_int = line.score_diff.round() as i32;
                if d_int > 0 {
                    format!("+{d_int}")
                } else {
                    format!("{d_int}")
                }
            } else {
                format!("{:+.2}", line.score_diff)
            };
            let pv_str: String = line
                .pv
                .iter()
                .map(|&m| format_move(m))
                .collect::<Vec<_>>()
                .join(" ");

            out.push(format!(
                "info depth {} seldepth {}{} multipv {} score diff {} wdl {} {} {} nodes {} nps {} hashfull {} pv {}",
                line.depth,
                detailed.seldepth.max(line.depth),
                exact_tok,
                line.rank,
                diff_str,
                line.wdl_permille[0],
                line.wdl_permille[1],
                line.wdl_permille[2],
                res.nodes,
                nps,
                detailed.hashfull_permille,
                pv_str
            ));
        }

        match res.best_move {
            Some(mv) => out.push(format!("bestmove {}", format_move(mv))),
            None => out.push("bestmove none".to_owned()),
        }
        out
    }

    fn cmd_eval(&mut self) -> Vec<String> {
        let Some(view) = &self.current_view else {
            return vec!["info string error: no position loaded".to_owned()];
        };

        if let Some(st) = FastState::from_perfect_bot_view(view) {
            let raw = eval_heuristic(&st, &self.fast_catalog, self.goal_mode);
            let diff = score_to_card_diff(raw, self.goal_mode, st.ply >= 9);
            let sd_carry = (eval_sudden_death_carryover(&st, &self.fast_catalog) as f32) / 1000.0;
            return vec![format!(
                "info eval diff {:+.2} sd_carryover {:+.2} closed_worlds 0",
                diff, sd_carry
            )];
        }

        // Closed position: average static evaluation & SD carryover over sampled worlds.
        let worlds = self.determinizations.clamp(4, 64);
        let mut rng = Mulberry32::new(0xE1A1_0001 ^ self.search_counter);
        let mut diff_sum = 0.0f32;
        let mut sd_sum = 0.0f32;

        for _ in 0..worlds {
            let opp = sample_opponent_hand(view, &self.fast_catalog, &mut rng);
            let st = FastState::from_bot_view_with_opp_hand(view, &opp);
            let raw = eval_heuristic(&st, &self.fast_catalog, self.goal_mode);
            diff_sum += score_to_card_diff(raw, self.goal_mode, st.ply >= 9);
            sd_sum += (eval_sudden_death_carryover(&st, &self.fast_catalog) as f32) / 1000.0;
        }

        vec![format!(
            "info eval diff {:+.2} sd_carryover {:+.2} closed_worlds {}",
            diff_sum / (worlds as f32),
            sd_sum / (worlds as f32),
            worlds
        )]
    }
}
