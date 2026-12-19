// SPDX-License-Identifier: GPL-3.0-only
//! Complete-information solver: Iterative Deepening + Negamax/PVS + Alpha-Beta +
//! Zobrist Transposition Table + Tactical Move Ordering + Multi-PV + Exact Solver.
//!
//! Strictly upholds `docs/07` Section 3.2: NEVER applies naive D4 board coordinate
//! symmetry that would invalidate non-rotatable hand card ranks.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ttt_core::{MoveAction, RuleFlags};

use crate::eval::{
    SCORE_INF, eval_heuristic, eval_terminal, score_to_card_diff, score_to_wdl_permille,
};
use crate::fast_board::{EMPTY_CELL, FastCatalog, FastMove, FastState, NEIGHBORS, fast_elem_mod};
use crate::tt::{BOUND_EXACT, BOUND_LOWER, BOUND_UPPER, TranspositionTable};
use crate::{GoalMode, MultiPvEntry};

const MAX_PLY: usize = 10;

/// Output returned by the complete-information search kernel.
#[derive(Debug, Clone)]
pub struct CompleteSearchOutput {
    pub lines: Vec<MultiPvEntry>,
    pub nodes: u64,
    pub seldepth: u8,
    pub elapsed_ms: u64,
    pub hashfull_permille: u16,
}

/// Parameters controlling a complete-information search invocation.
#[derive(Debug, Clone)]
pub struct CompleteSearchParams {
    pub goal: GoalMode,
    pub movetime_ms: Option<u64>,
    pub max_depth: Option<u8>,
    pub max_nodes: Option<u64>,
    pub multipv: usize,
    pub exact_solve: bool,
}

/// Fast move-ordering heuristic score (no state copy required).
///
/// Priority hierarchy (`docs/07` 3.1):
/// 1. TT `best_move`
/// 2. `Same` / `Plus` triggers (potential Combo)
/// 3. Basic captures (descending by flip count)
/// 4. Killer moves
/// 5. Elemental `+1` match & low-exposure safe placement
pub fn score_move_order(
    state: &FastState,
    mv: FastMove,
    tt_move: FastMove,
    killers: [FastMove; 2],
    cat: &FastCatalog,
) -> i32 {
    if mv == tt_move {
        return 1_000_000;
    }

    let actor = state.turn;
    let cell = usize::from(mv.cell());
    let cid = usize::from(state.hands[usize::from(actor)][usize::from(mv.slot_bit())]);
    let my_ranks = cat.ranks[cid];
    let rules = state.rules;
    let my_mod = fast_elem_mod(rules, cat.elem[cid], state.cell_elem[cell]);

    let mut basic_flips = 0i32;
    let mut same_matches = 0u8;
    let mut same_enemy_hit = false;
    let mut plus_sums = [0u8; 21];
    let mut plus_hit = false;
    let mut empty_exposure = 0i32;
    let same_active = (rules & RuleFlags::SAME) != 0;
    let same_wall = same_active && (rules & RuleFlags::SAME_WALL) != 0;
    let plus_active = (rules & RuleFlags::PLUS) != 0;

    let mut plus_enemy_sums = [0u8; 4];
    let mut plus_enemy_cnt = 0usize;

    for dir in 0..4usize {
        let nbr = NEIGHBORS[cell][dir];
        if nbr == EMPTY_CELL {
            if same_wall && my_ranks[dir] == 10 {
                same_matches += 1;
            }
            continue;
        }
        let nbr_bit = 1u16 << nbr;
        if (state.cells_occ_mask & nbr_bit) == 0 {
            let eff = i32::from(my_ranks[dir]) + i32::from(my_mod);
            empty_exposure += eff - 5;
            continue;
        }

        let nbr_u = usize::from(nbr);
        let nbr_cid = usize::from(state.cells_card[nbr_u]);
        let nbr_raw = cat.ranks[nbr_cid][dir ^ 1];
        let is_enemy = state.cell_owner(nbr) != actor;

        if same_active {
            if my_ranks[dir] == nbr_raw {
                same_matches += 1;
                if is_enemy {
                    same_enemy_hit = true;
                }
            } else if state.profile == 0 && is_enemy && my_ranks[dir] >= nbr_raw {
                same_enemy_hit = true;
            }
        }

        if plus_active {
            let s = my_ranks[dir] + nbr_raw;
            plus_sums[usize::from(s)] += 1;
            if is_enemy {
                plus_enemy_sums[plus_enemy_cnt] = s;
                plus_enemy_cnt += 1;
            }
        }

        if is_enemy {
            let nbr_mod = fast_elem_mod(rules, cat.elem[nbr_cid], state.cell_elem[nbr_u]);
            let my_eff = i32::from(my_ranks[dir]) + i32::from(my_mod);
            let nbr_eff = i32::from(nbr_raw) + i32::from(nbr_mod);
            if my_eff > nbr_eff {
                basic_flips += 1;
            }
        }
    }

    if plus_active {
        for &s in &plus_enemy_sums[..plus_enemy_cnt] {
            if plus_sums[usize::from(s)] >= 2 {
                plus_hit = true;
                break;
            }
        }
    }

    let special_trigger = (same_active && same_matches >= 2 && same_enemy_hit) || plus_hit;
    let elem_bonus = i32::from(my_mod) * 2_000;

    if special_trigger {
        500_000 + basic_flips * 10_000 + elem_bonus + empty_exposure * 20
    } else if basic_flips > 0 {
        100_000 + basic_flips * 15_000 + elem_bonus + empty_exposure * 20
    } else if mv == killers[0] {
        50_000 + elem_bonus + empty_exposure * 20
    } else if mv == killers[1] {
        45_000 + elem_bonus + empty_exposure * 20
    } else {
        // Quiet placement: prefer Elemental +1, corners (fewer exposed edges), and sturdy exposed ranks.
        let corner_bonus = match cell {
            0 | 2 | 6 | 8 => 1_200,
            4 => 400,
            _ => 700,
        };
        10_000 + elem_bonus + corner_bonus + empty_exposure * 120
    }
}

/// Sort `moves[0..count]` descending by move-ordering score using insertion sort
/// (optimal for small `count <= 45` stack arrays).
#[inline]
fn sort_moves(moves: &mut [FastMove; 45], scores: &mut [i32; 45], count: usize) {
    for i in 1..count {
        let mv = moves[i];
        let sc = scores[i];
        let mut j = i;
        while j > 0 && scores[j - 1] < sc {
            moves[j] = moves[j - 1];
            scores[j] = scores[j - 1];
            j -= 1;
        }
        moves[j] = mv;
        scores[j] = sc;
    }
}

struct SearchWorker<'a> {
    cat: &'a FastCatalog,
    tt: &'a mut TranspositionTable,
    goal: GoalMode,
    deadline: Option<Instant>,
    max_nodes: Option<u64>,
    stop_flag: Option<Arc<AtomicBool>>,
    nodes: u64,
    seldepth: u8,
    aborted: bool,
    allow_abort: bool,
    killers: [[FastMove; 2]; MAX_PLY],
    pv_table: [[FastMove; MAX_PLY]; MAX_PLY],
    pv_len: [usize; MAX_PLY],
}

impl<'a> SearchWorker<'a> {
    fn new(
        cat: &'a FastCatalog,
        tt: &'a mut TranspositionTable,
        goal: GoalMode,
        deadline: Option<Instant>,
        max_nodes: Option<u64>,
        stop_flag: Option<Arc<AtomicBool>>,
    ) -> Self {
        Self {
            cat,
            tt,
            goal,
            deadline,
            max_nodes,
            stop_flag,
            nodes: 0,
            seldepth: 0,
            aborted: false,
            allow_abort: false,
            killers: [[FastMove::NONE; 2]; MAX_PLY],
            pv_table: [[FastMove::NONE; MAX_PLY]; MAX_PLY],
            pv_len: [0; MAX_PLY],
        }
    }

    #[inline]
    fn check_abort(&mut self) -> bool {
        if self.aborted {
            return true;
        }
        if !self.allow_abort {
            return false;
        }
        if let Some(limit) = self.max_nodes
            && self.nodes >= limit
        {
            self.aborted = true;
            return true;
        }
        if (self.nodes & 1023) == 0 {
            if let Some(flag) = &self.stop_flag
                && flag.load(Ordering::Relaxed)
            {
                self.aborted = true;
                return true;
            }
            if let Some(dl) = self.deadline
                && Instant::now() >= dl
            {
                self.aborted = true;
                return true;
            }
        }
        false
    }

    #[inline]
    fn record_killer(&mut self, ply_from_root: usize, mv: FastMove) {
        if ply_from_root < MAX_PLY && self.killers[ply_from_root][0] != mv {
            self.killers[ply_from_root][1] = self.killers[ply_from_root][0];
            self.killers[ply_from_root][0] = mv;
        }
    }

    #[inline]
    fn update_pv(&mut self, ply: usize, mv: FastMove) {
        if ply >= MAX_PLY {
            return;
        }
        self.pv_table[ply][0] = mv;
        let child_ply = ply + 1;
        let child_len = if child_ply < MAX_PLY {
            self.pv_len[child_ply].min(MAX_PLY - 1 - ply)
        } else {
            0
        };
        for i in 0..child_len {
            self.pv_table[ply][1 + i] = self.pv_table[child_ply][i];
        }
        self.pv_len[ply] = 1 + child_len;
    }

    /// Recursive Negamax + PVS + Alpha-Beta with Zobrist Transposition Table.
    fn negamax(
        &mut self,
        state: &FastState,
        depth: u8,
        mut alpha: i32,
        mut beta: i32,
        ply_from_root: usize,
    ) -> i32 {
        self.nodes += 1;
        if ply_from_root as u8 > self.seldepth {
            self.seldepth = ply_from_root as u8;
        }
        if ply_from_root < MAX_PLY {
            self.pv_len[ply_from_root] = 0;
        }

        if self.check_abort() {
            return 0;
        }

        if state.ply >= 9 {
            return eval_terminal(state, self.cat, self.goal);
        }
        if depth == 0 {
            return eval_heuristic(state, self.cat, self.goal);
        }

        let orig_alpha = alpha;
        let orig_beta = beta;
        let mut tt_move = FastMove::NONE;

        if let Some(entry) = self.tt.probe(state.zobrist) {
            tt_move = FastMove(entry.best_move);
            if entry.depth >= depth {
                match entry.bound {
                    BOUND_EXACT => return entry.score,
                    BOUND_LOWER => alpha = alpha.max(entry.score),
                    BOUND_UPPER => beta = beta.min(entry.score),
                    _ => {}
                }
                if alpha >= beta {
                    return entry.score;
                }
            }
        }

        let mut moves = [FastMove::NONE; 45];
        let count = state.generate_moves(&mut moves);
        if count == 0 {
            return eval_terminal(state, self.cat, self.goal);
        }

        let killers = if ply_from_root < MAX_PLY {
            self.killers[ply_from_root]
        } else {
            [FastMove::NONE; 2]
        };

        let mut order_scores = [0i32; 45];
        for i in 0..count {
            order_scores[i] = score_move_order(state, moves[i], tt_move, killers, self.cat);
        }
        sort_moves(&mut moves, &mut order_scores, count);

        let mut best_score = -SCORE_INF;
        let mut best_move = moves[0];

        for (idx, &mv) in moves[..count].iter().enumerate() {
            let mut next = *state;
            next.apply_move(mv, self.cat);

            let score = if idx == 0 {
                -self.negamax(&next, depth - 1, -beta, -alpha, ply_from_root + 1)
            } else {
                // Principal Variation Search (zero-window scout).
                let mut s = -self.negamax(&next, depth - 1, -alpha - 1, -alpha, ply_from_root + 1);
                if !self.aborted && s > alpha && s < beta {
                    s = -self.negamax(&next, depth - 1, -beta, -alpha, ply_from_root + 1);
                }
                s
            };

            if self.aborted {
                return 0;
            }

            if score > best_score {
                best_score = score;
                best_move = mv;
                if score > alpha {
                    alpha = score;
                    self.update_pv(ply_from_root, mv);
                }
            }

            if alpha >= beta {
                self.record_killer(ply_from_root, mv);
                break;
            }
        }

        let bound = if best_score <= orig_alpha {
            BOUND_UPPER
        } else if best_score >= orig_beta {
            BOUND_LOWER
        } else {
            BOUND_EXACT
        };
        self.tt
            .store(state.zobrist, depth, bound, best_score, best_move);

        best_score
    }

    /// Reconstruct a full legal `Vec<MoveAction>` PV starting from `root_state` and `first_move`,
    /// combining the triangular PV table with TT continuation when truncated by TT cutoffs.
    /// Also returns `Option<i8>` containing the exact terminal net card diff if the PV reaches `ply == 9`.
    fn reconstruct_pv_and_terminal_diff(
        &self,
        root_state: &FastState,
        first_move: FastMove,
        max_len: usize,
    ) -> (Vec<MoveAction>, Option<i8>) {
        let mut pv_actions = Vec::with_capacity(max_len);
        let mut cur = *root_state;
        let root_side = root_state.turn;

        // Gather candidate FastMoves from pv_table[0] first.
        let mut step = 0usize;
        while cur.ply < 9 && step < max_len {
            let mv = if step == 0 {
                first_move
            } else if step < self.pv_len[0] {
                self.pv_table[0][step]
            } else if let Some(entry) = self.tt.probe(cur.zobrist) {
                FastMove(entry.best_move)
            } else {
                FastMove::NONE
            };

            if mv.is_none() {
                break;
            }
            let side = usize::from(cur.turn);
            let slot_bit = mv.slot_bit();
            let cell = mv.cell();
            if slot_bit >= 5
                || cell >= 9
                || (cur.hand_mask[side] & (1u8 << slot_bit)) == 0
                || cur.is_occupied(cell)
            {
                break;
            }

            pv_actions.push(mv.to_move_action(cur.hand_mask[side]));
            cur.apply_move(mv, self.cat);
            step += 1;
        }

        let exact_diff = if cur.ply >= 9 {
            let my = cur.score(root_side) as i8;
            let opp = cur.score(root_side ^ 1) as i8;
            Some(my - opp)
        } else {
            None
        };

        (pv_actions, exact_diff)
    }

    /// Search root moves (skipping `excluded`) at a fixed `depth` with optional aspiration window.
    #[allow(clippy::too_many_arguments)]
    fn search_root_pass(
        &mut self,
        root_state: &FastState,
        root_moves: &[FastMove],
        excluded: &[bool],
        depth: u8,
        prev_score: Option<i32>,
        store_root_tt: bool,
    ) -> Option<(FastMove, i32)> {
        let mut candidates = [FastMove::NONE; 45];
        let mut cand_scores = [0i32; 45];
        let mut count = 0usize;

        let tt_move = self
            .tt
            .probe(root_state.zobrist)
            .map(|e| FastMove(e.best_move))
            .unwrap_or(FastMove::NONE);

        for (i, &mv) in root_moves.iter().enumerate() {
            if excluded[i] {
                continue;
            }
            candidates[count] = mv;
            cand_scores[count] =
                score_move_order(root_state, mv, tt_move, self.killers[0], self.cat);
            count += 1;
        }
        if count == 0 {
            return None;
        }
        sort_moves(&mut candidates, &mut cand_scores, count);

        // Aspiration window for depth >= 3 when previous depth gave a score.
        let mut alpha = -SCORE_INF;
        let mut beta = SCORE_INF;
        let mut use_aspiration = false;
        if depth >= 3
            && let Some(ps) = prev_score
        {
            alpha = (ps - 1_500).max(-SCORE_INF);
            beta = (ps + 1_500).min(SCORE_INF);
            use_aspiration = true;
        }

        loop {
            self.pv_len[0] = 0;
            let orig_alpha = alpha;
            let mut best_score = -SCORE_INF;
            let mut best_move = candidates[0];

            for (idx, &mv) in candidates[..count].iter().enumerate() {
                let mut next = *root_state;
                next.apply_move(mv, self.cat);

                let score = if idx == 0 {
                    -self.negamax(&next, depth - 1, -beta, -alpha, 1)
                } else {
                    let mut s = -self.negamax(&next, depth - 1, -alpha - 1, -alpha, 1);
                    if !self.aborted && s > alpha && s < beta {
                        s = -self.negamax(&next, depth - 1, -beta, -alpha, 1);
                    }
                    s
                };

                if self.aborted {
                    return None;
                }

                if score > best_score {
                    best_score = score;
                    best_move = mv;
                    if score > alpha {
                        alpha = score;
                        self.update_pv(0, mv);
                    }
                }

                if alpha >= beta {
                    break;
                }
            }

            if use_aspiration && (best_score <= orig_alpha || best_score >= beta) {
                // Aspiration fail-low or fail-high -> widen to full window and re-search.
                alpha = -SCORE_INF;
                beta = SCORE_INF;
                use_aspiration = false;
                continue;
            }

            if store_root_tt {
                self.tt.store(
                    root_state.zobrist,
                    depth,
                    BOUND_EXACT,
                    best_score,
                    best_move,
                );
            }
            return Some((best_move, best_score));
        }
    }
}

/// Run complete-information Iterative Deepening PVS + TT search with Multi-PV & Exact Solve support.
pub fn search_complete_info(
    root_state: &FastState,
    cat: &FastCatalog,
    tt: &mut TranspositionTable,
    params: &CompleteSearchParams,
    stop_flag: Option<Arc<AtomicBool>>,
) -> CompleteSearchOutput {
    let start = Instant::now();
    let remaining = 9u8.saturating_sub(root_state.ply);
    let mut root_moves_buf = [FastMove::NONE; 45];
    let root_count = root_state.generate_moves(&mut root_moves_buf);

    if root_count == 0 || remaining == 0 {
        return CompleteSearchOutput {
            lines: Vec::new(),
            nodes: 0,
            seldepth: 0,
            elapsed_ms: 0,
            hashfull_permille: tt.hashfull_permille(),
        };
    }

    let root_moves = &root_moves_buf[..root_count];
    let num_pv = params.multipv.max(1).min(root_count);
    let target_depth = if params.exact_solve {
        remaining
    } else {
        params.max_depth.unwrap_or(remaining).min(remaining).max(1)
    };

    let deadline = if params.exact_solve && params.movetime_ms.is_none() {
        None
    } else {
        params
            .movetime_ms
            .map(|ms| start + Duration::from_millis(ms))
    };

    tt.new_search();
    let mut worker = SearchWorker::new(cat, tt, params.goal, deadline, params.max_nodes, stop_flag);

    let mut committed_lines: Vec<MultiPvEntry> = Vec::with_capacity(num_pv);
    let mut prev_pv_scores: Vec<Option<i32>> = vec![None; num_pv];

    for depth in 1..=target_depth {
        // Never abort depth 1 so we always return a valid best move.
        worker.allow_abort = depth > 1;
        let is_exact = depth >= remaining;

        let mut excluded = [false; 45];
        let mut depth_lines: Vec<MultiPvEntry> = Vec::with_capacity(num_pv);
        let mut depth_completed = true;

        for (pv_idx, prev_score) in prev_pv_scores.iter_mut().enumerate().take(num_pv) {
            let store_tt = pv_idx == 0;
            let res = worker.search_root_pass(
                root_state,
                root_moves,
                &excluded[..root_count],
                depth,
                *prev_score,
                store_tt,
            );

            let Some((best_mv, best_score)) = res else {
                depth_completed = false;
                break;
            };

            *prev_score = Some(best_score);

            // Mark chosen move excluded for subsequent Multi-PV lines at this depth.
            for (i, &m) in root_moves.iter().enumerate() {
                if m == best_mv {
                    excluded[i] = true;
                    break;
                }
            }

            let (pv, exact_term_diff) = worker.reconstruct_pv_and_terminal_diff(
                root_state,
                best_mv,
                usize::from(remaining),
            );

            let (score_diff, wdl_permille) = if is_exact {
                if params.goal == GoalMode::MaxDiff {
                    let wdl = score_to_wdl_permille(best_score, params.goal, true);
                    let diff = if wdl[1] == 1000 {
                        0.0
                    } else {
                        score_to_card_diff(best_score, params.goal, true)
                    };
                    (diff, wdl)
                } else if let Some(td) = exact_term_diff {
                    let wdl = if td > 0 {
                        [1000, 0, 0]
                    } else if td < 0 {
                        [0, 0, 1000]
                    } else {
                        [0, 1000, 0]
                    };
                    (f32::from(td), wdl)
                } else {
                    (
                        score_to_card_diff(best_score, params.goal, true),
                        score_to_wdl_permille(best_score, params.goal, true),
                    )
                }
            } else {
                (
                    score_to_card_diff(best_score, params.goal, false),
                    score_to_wdl_permille(best_score, params.goal, false),
                )
            };

            let best_action =
                best_mv.to_move_action(root_state.hand_mask[usize::from(root_state.turn)]);
            depth_lines.push(MultiPvEntry {
                rank: pv_idx + 1,
                best_move: best_action,
                score_diff,
                wdl_permille,
                depth,
                exact: is_exact,
                pv: if pv.is_empty() { vec![best_action] } else { pv },
            });
        }

        if depth_completed && !depth_lines.is_empty() {
            committed_lines = depth_lines;
        }
        if worker.aborted || is_exact {
            break;
        }
        // Check soft deadline before starting next depth.
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            break;
        }
    }

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let nodes = worker.nodes;
    let seldepth = worker.seldepth;
    let hashfull_permille = worker.tt.hashfull_permille();

    CompleteSearchOutput {
        lines: committed_lines,
        nodes,
        seldepth,
        elapsed_ms,
        hashfull_permille,
    }
}

/// Result of evaluating a single root move in one determinized Closed world.
#[derive(Debug, Clone)]
pub struct WorldMoveEval {
    pub fast_move: FastMove,
    pub move_action: MoveAction,
    /// Utility in card-diff scale (`-8.0..=+8.0`, goal-aware).
    pub utility: f32,
    /// Raw net card diff (`-8.0..=+8.0`).
    pub card_diff: f32,
    /// `1` = win, `0` = draw, `-1` = loss (when exact, or thresholded heuristic).
    pub outcome_sign: i8,
    pub exact: bool,
    pub pv: Vec<MoveAction>,
}

/// Evaluate ALL deduplicated legal root moves in a single determinized world using shared TT.
/// Used by `belief.rs` PIMC aggregation so every world produces a full utility vector across moves.
pub fn evaluate_world_all_moves(
    root_state: &FastState,
    cat: &FastCatalog,
    tt: &mut TranspositionTable,
    depth: u8,
    goal: GoalMode,
    deadline: Option<Instant>,
    stop_flag: Option<Arc<AtomicBool>>,
) -> (Vec<WorldMoveEval>, u64, bool) {
    let remaining = 9u8.saturating_sub(root_state.ply);
    let eff_depth = depth.min(remaining).max(1);
    let is_exact = eff_depth >= remaining;

    let mut root_moves_buf = [FastMove::NONE; 45];
    let root_count = root_state.generate_moves(&mut root_moves_buf);
    if root_count == 0 {
        return (Vec::new(), 0, false);
    }

    tt.new_search();
    let mut worker = SearchWorker::new(cat, tt, goal, deadline, None, stop_flag);
    worker.allow_abort = true;

    let hand_mask = root_state.hand_mask[usize::from(root_state.turn)];
    let mut results = Vec::with_capacity(root_count);

    for &mv in &root_moves_buf[..root_count] {
        let mut next = *root_state;
        next.apply_move(mv, cat);
        worker.pv_len[1] = 0;

        let score = if eff_depth <= 1 {
            worker.nodes += 1;
            if next.ply >= 9 {
                -eval_terminal(&next, cat, goal)
            } else {
                -eval_heuristic(&next, cat, goal)
            }
        } else {
            -worker.negamax(&next, eff_depth - 1, -SCORE_INF, SCORE_INF, 1)
        };

        if worker.aborted {
            return (results, worker.nodes, true);
        }

        worker.update_pv(0, mv);
        let (pv, exact_diff) =
            worker.reconstruct_pv_and_terminal_diff(root_state, mv, usize::from(eff_depth));

        let card_diff = if is_exact && goal == GoalMode::MaxDiff {
            if score_to_wdl_permille(score, goal, true)[1] == 1000 {
                0.0
            } else {
                score_to_card_diff(score, goal, true)
            }
        } else if is_exact {
            exact_diff
                .map(f32::from)
                .unwrap_or_else(|| score_to_card_diff(score, goal, true))
        } else {
            score_to_card_diff(score, goal, false)
        };

        // Utility incorporates goal shaping (e.g., WinOnly emphasizes win/loss, DirectSafe rare cards,
        // SD carryover breaks 5-5 ties cleanly).
        let utility = match goal {
            GoalMode::WinOnly => {
                if is_exact {
                    if card_diff > 0.5 {
                        4.0 + card_diff * 0.25
                    } else if card_diff < -0.5 {
                        -4.0 + card_diff * 0.25
                    } else {
                        (score as f32) / 1000.0
                    }
                } else {
                    (score as f32) / 1000.0
                }
            }
            GoalMode::MaxDiff | GoalMode::DirectSafe => (score as f32) / 1000.0,
        };

        let outcome_sign = if card_diff > 0.5 {
            1
        } else if card_diff < -0.5 {
            -1
        } else {
            0
        };

        let action = mv.to_move_action(hand_mask);
        results.push(WorldMoveEval {
            fast_move: mv,
            move_action: action,
            utility,
            card_diff,
            outcome_sign,
            exact: is_exact,
            pv: if pv.is_empty() { vec![action] } else { pv },
        });
    }

    (results, worker.nodes, false)
}
