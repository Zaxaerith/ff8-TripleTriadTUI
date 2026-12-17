// SPDX-License-Identifier: GPL-3.0-only
//! Imperfect-information (non-Open / Closed) belief sampling, Determinized PIMC,
//! Single-Observer IS-MCTS (early game), and CVaR tail-risk aversion.
//!
//! Strictly observes `&BotView` only — NEVER accesses hidden hand cards or match RNG.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ttt_core::{BotView, CARD_COUNT, CardId, MoveAction, Mulberry32, TradeRule};

use crate::eval::{eval_heuristic, eval_terminal, score_to_card_diff};
use crate::fast_board::{FastCatalog, FastMove, FastState};
use crate::search::{evaluate_world_all_moves, score_move_order};
use crate::tt::TranspositionTable;
use crate::{GoalMode, MultiPvEntry, SearchConfig};

/// Output of an imperfect-information belief search.
#[derive(Debug, Clone)]
pub struct BeliefSearchOutput {
    pub lines: Vec<MultiPvEntry>,
    pub nodes: u64,
    pub elapsed_ms: u64,
    pub worlds_sampled: usize,
    pub hashfull_permille: u16,
}

/// Build the boolean mask of Lv8–10 unique rare cards (`is_rare`) already accounted for
/// on the visible board, in our own hand, or in revealed opponent cards (`opp_known_cards`).
pub fn observable_used_rares(view: &BotView, cat: &FastCatalog) -> [bool; CARD_COUNT] {
    let mut used = [false; CARD_COUNT];

    for bc in view.board.iter().flatten() {
        let id = usize::from(bc.card_id);
        if id < CARD_COUNT && cat.is_rare[id] {
            used[id] = true;
        }
    }
    for &cid in &view.my_hand {
        let id = usize::from(cid);
        if id < CARD_COUNT && cat.is_rare[id] {
            used[id] = true;
        }
    }
    for cid in view.opp_known_cards.iter().flatten() {
        let id = usize::from(*cid);
        if id < CARD_COUNT && cat.is_rare[id] {
            used[id] = true;
        }
    }

    used
}

/// Infer a plausible average opponent card level (`1..=10`) strictly from observable `BotView` data.
fn infer_opponent_level(view: &BotView, cat: &FastCatalog) -> i32 {
    let opp_side = view.side.flip();
    let mut sum = 0i32;
    let mut count = 0i32;

    for bc in view.board.iter().flatten() {
        if bc.initial_owner == opp_side {
            sum += i32::from(cat.level[usize::from(bc.card_id)]);
            count += 1;
        }
    }
    for cid in view.opp_known_cards.iter().flatten() {
        sum += i32::from(cat.level[usize::from(*cid)]);
        count += 1;
    }

    if count > 0 {
        return (sum / count).clamp(1, 10);
    }

    // No opponent cards seen yet: center around our own hand's mean level.
    if !view.my_hand.is_empty() {
        let my_sum: i32 = view
            .my_hand
            .iter()
            .map(|&cid| i32::from(cat.level[usize::from(cid)]))
            .sum();
        return (my_sum / view.my_hand.len() as i32).clamp(1, 10);
    }

    4
}

/// Sample one legal opponent hand strictly from observable `&BotView` constraints:
/// - Preserves every revealed card in `view.opp_known_cards` (e.g., Sudden Death carryover).
/// - Strictly excludes Lv8–10 unique rare cards already present on the board, in `view.my_hand`,
///   or already picked in this sampled hand.
/// - Respects `view.opp_pool_prior` when present (allowed levels + candidate rares, excluding PuPu).
pub fn sample_opponent_hand(
    view: &BotView,
    cat: &FastCatalog,
    rng: &mut Mulberry32,
) -> Vec<CardId> {
    let opp_count = usize::from(view.opp_hand_count).min(5);
    let mut hand: Vec<Option<CardId>> = Vec::with_capacity(opp_count);
    for i in 0..opp_count {
        let known = view.opp_known_cards.get(i).copied().flatten();
        hand.push(known);
    }

    let unknown_indices: Vec<usize> = hand
        .iter()
        .enumerate()
        .filter_map(|(idx, opt)| if opt.is_none() { Some(idx) } else { None })
        .collect();

    if unknown_indices.is_empty() {
        return hand.into_iter().flatten().collect();
    }

    let mut forbidden_rare = observable_used_rares(view, cat);
    let mut picked_in_hand = [false; CARD_COUNT];
    for cid in hand.iter().flatten() {
        picked_in_hand[usize::from(*cid)] = true;
    }

    let mut fill_cursor = 0usize;

    if let Some(prior) = &view.opp_pool_prior {
        // 1. Sample candidate rare cards with PS1-like decaying hit probability.
        let mut threshold = 40u32;
        let mut cand_rares: Vec<CardId> = prior
            .possible_rare_cards
            .iter()
            .copied()
            .filter(|&cid| {
                let u = usize::from(cid);
                u < CARD_COUNT && !forbidden_rare[u] && !picked_in_hand[u]
            })
            .collect();
        rng.shuffle(&mut cand_rares);

        for rare_id in cand_rares {
            if fill_cursor >= unknown_indices.len() {
                break;
            }
            if threshold > 0 && rng.gen_range_u32(100) < threshold {
                let slot = unknown_indices[fill_cursor];
                hand[slot] = Some(rare_id);
                let u = usize::from(rare_id);
                if cat.is_rare[u] {
                    forbidden_rare[u] = true;
                }
                picked_in_hand[u] = true;
                fill_cursor += 1;
                threshold >>= 1;
            }
        }

        // 2. Fill remaining unknown slots from allowed levels (excluding PuPu and forbidden rares).
        let mut level_mask = 0u16;
        for &lvl in &prior.allowed_levels {
            if (1..=10).contains(&lvl) {
                level_mask |= 1u16 << lvl;
            }
        }
        if level_mask == 0 {
            level_mask = 0b0000_0000_1111_1110; // Lv1..=7 fallback
        }

        let mut pool: Vec<CardId> = (0..CARD_COUNT as u8)
            .filter(|&cid| {
                let u = usize::from(cid);
                let lvl = cat.level[u];
                (level_mask & (1u16 << lvl)) != 0
                    && !cat.excluded_from_npc_tier[u]
                    && !forbidden_rare[u]
                    && !picked_in_hand[u]
            })
            .collect();

        // Fallback if unique pool is smaller than remaining unknown slots.
        if pool.len() < unknown_indices.len() - fill_cursor {
            pool = (0..CARD_COUNT as u8)
                .filter(|&cid| {
                    let u = usize::from(cid);
                    !cat.excluded_from_npc_tier[u] && !forbidden_rare[u]
                })
                .collect();
        }

        while fill_cursor < unknown_indices.len() && !pool.is_empty() {
            let pick = rng.gen_range_usize(pool.len());
            let cid = pool.swap_remove(pick);
            let slot = unknown_indices[fill_cursor];
            hand[slot] = Some(cid);
            let u = usize::from(cid);
            if cat.is_rare[u] {
                forbidden_rare[u] = true;
            }
            picked_in_hand[u] = true;
            fill_cursor += 1;
        }
    } else {
        // Generic belief prior without NPC table: smooth level kernel around inferred opponent level.
        let center_lvl = infer_opponent_level(view, cat);
        let mut weighted_pool: Vec<(CardId, u32)> = Vec::with_capacity(CARD_COUNT);
        let mut total_weight = 0u32;

        for cid in 0..CARD_COUNT as u8 {
            let u = usize::from(cid);
            if forbidden_rare[u] || cat.excluded_from_npc_tier[u] {
                continue;
            }
            let lvl = i32::from(cat.level[u]);
            let dist = (lvl - center_lvl).abs();
            let mut w = (18 - dist * 3).max(1) as u32;
            // Rare Lv8-10 cards are less frequent unless inferred level is high.
            if cat.is_rare[u] && center_lvl < 7 {
                w = (w / 4).max(1);
            }
            // Mildly prefer distinct cards inside a single opponent hand.
            if picked_in_hand[u] {
                w = (w / 3).max(1);
            }
            weighted_pool.push((cid, w));
            total_weight += w;
        }

        while fill_cursor < unknown_indices.len() && total_weight > 0 {
            let mut roll = rng.gen_range_u32(total_weight);
            let mut chosen_idx = 0usize;
            for (i, &(_, w)) in weighted_pool.iter().enumerate() {
                if roll < w {
                    chosen_idx = i;
                    break;
                }
                roll -= w;
            }

            let (cid, w) = weighted_pool[chosen_idx];
            let slot = unknown_indices[fill_cursor];
            hand[slot] = Some(cid);
            fill_cursor += 1;

            let u = usize::from(cid);
            if cat.is_rare[u] {
                forbidden_rare[u] = true;
                total_weight -= w;
                weighted_pool.swap_remove(chosen_idx);
            } else {
                picked_in_hand[u] = true;
            }
        }
    }

    // Final safety guarantee: never leave None (fill with lowest non-rare card if exhausted).
    hand.into_iter().map(|opt| opt.unwrap_or(0)).collect()
}

/// Compute effective risk-aversion weight `lambda_risk` in `[0.0, 1.0]` combining
/// `config.risk_aversion` with trade-rule and rare-card exposure awareness (`docs/07` 4.2).
pub fn effective_risk_lambda(view: &BotView, cat: &FastCatalog, config: &SearchConfig) -> f32 {
    let mut lambda = f32::from(config.risk_aversion.min(100)) / 100.0;

    let holding_rare = view
        .my_hand
        .iter()
        .any(|&cid| cat.is_rare[usize::from(cid)])
        || view
            .board
            .iter()
            .flatten()
            .any(|bc| bc.initial_owner == view.side && cat.is_rare[usize::from(bc.card_id)]);

    match view.trade_rule {
        TradeRule::All => {
            // High-stakes All rule: automatically boost robustness against tail wipeouts.
            lambda = (lambda + 0.30).min(1.0);
        }
        TradeRule::Direct => {
            if holding_rare {
                lambda = (lambda + 0.20).min(1.0);
            }
        }
        TradeRule::One | TradeRule::Diff => {
            if holding_rare && config.risk_aversion > 0 {
                lambda = (lambda + 0.12).min(1.0);
            }
            // Under One trade rule when already trailing, slightly reduce conservatism to seek comeback.
            if view.trade_rule == TradeRule::One {
                let (my_s, opp_s) = match view.side {
                    ttt_core::Owner::Player => (view.score_player(), view.score_opponent()),
                    ttt_core::Owner::Opponent => (view.score_opponent(), view.score_player()),
                };
                if my_s < opp_s {
                    lambda *= 0.75;
                }
            }
        }
        TradeRule::None => {}
    }

    lambda.clamp(0.0, 1.0)
}

/// Compute $\text{CVaR}_{20\%}(-U)$ — the average loss across the worst 20% of worlds.
pub fn cvar_20_loss(utilities: &[f32]) -> f32 {
    if utilities.is_empty() {
        return 0.0;
    }
    let mut losses: Vec<f32> = utilities.iter().map(|&u| -u).collect();
    losses.sort_by(|a, b| b.total_cmp(a));
    let tail_k = ((losses.len() as f32) * 0.20).ceil() as usize;
    let k = tail_k.max(1).min(losses.len());
    losses[..k].iter().sum::<f32>() / (k as f32)
}

/// Evaluate risk-adjusted objective (`docs/07` 4.2):
/// $$V(m) = \text{mean}(U) - \lambda_{\text{risk}} \cdot \text{CVaR}_{20\%}(-U)$$
pub fn risk_adjusted_value(utilities: &[f32], lambda_risk: f32) -> f32 {
    if utilities.is_empty() {
        return 0.0;
    }
    let mean = utilities.iter().sum::<f32>() / (utilities.len() as f32);
    if lambda_risk <= 0.0 {
        return mean;
    }
    let cvar = cvar_20_loss(utilities);
    mean - lambda_risk * cvar
}

/// Lightweight Single-Observer Information-Set MCTS (SO-ISMCTS) for early-game (`ply <= 2`).
///
/// Shares a single root statistics tree across determinized worlds to mitigate PIMC
/// strategy fusion, returning per-root-move mean rollout value in `[-1.0, +1.0]`.
#[allow(clippy::too_many_arguments)]
fn run_early_so_ismcts(
    view: &BotView,
    root_moves: &[FastMove],
    cat: &FastCatalog,
    goal: GoalMode,
    iterations: usize,
    deadline: Option<Instant>,
    stop_flag: Option<&Arc<AtomicBool>>,
    rng: &mut Mulberry32,
) -> (Vec<f32>, u64) {
    let m_count = root_moves.len();
    let mut visits = vec![0u32; m_count];
    let mut total_val = vec![0.0f32; m_count];
    let mut nodes = 0u64;

    if m_count == 0 || iterations == 0 {
        return (vec![0.0; m_count], 0);
    }

    let c_explore = 1.15f32;

    for iter in 0..iterations {
        if (iter & 15) == 0 {
            if let Some(flag) = stop_flag
                && flag.load(Ordering::Relaxed)
            {
                break;
            }
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                break;
            }
        }

        let opp_hand = sample_opponent_hand(view, cat, rng);
        let root_state = FastState::from_bot_view_with_opp_hand(view, &opp_hand);

        // UCB1 selection over root information-set actions (all root moves are legal in every world).
        let total_visits = (iter as f32).max(1.0);
        let log_n = total_visits.ln();
        let mut chosen = 0usize;
        let mut best_ucb = f32::NEG_INFINITY;

        for i in 0..m_count {
            let v = visits[i];
            if v == 0 {
                chosen = i;
                break;
            }
            let mean = total_val[i] / (v as f32);
            let ucb = mean + c_explore * (log_n / (v as f32)).sqrt();
            if ucb > best_ucb {
                best_ucb = ucb;
                chosen = i;
            }
        }

        // Apply chosen root move, then perform a fast tactical-guided playout (3 plies + heuristic).
        let mut st = root_state;
        st.apply_move(root_moves[chosen], cat);
        nodes += 1;

        let root_turn = root_state.turn;
        let rollout_plies = 3u8.min(9u8.saturating_sub(st.ply));
        for _ in 0..rollout_plies {
            let mut buf = [FastMove::NONE; 45];
            let cnt = st.generate_moves(&mut buf);
            if cnt == 0 {
                break;
            }
            // Pick best tactical move with slight epsilon-greedy exploration (20%).
            let mv = if rng.gen_range_u32(100) < 20 {
                buf[rng.gen_range_usize(cnt)]
            } else {
                let mut best_m = buf[0];
                let mut best_s = i32::MIN;
                for &cand in &buf[..cnt] {
                    let sc = score_move_order(&st, cand, FastMove::NONE, [FastMove::NONE; 2], cat);
                    if sc > best_s {
                        best_s = sc;
                        best_m = cand;
                    }
                }
                best_m
            };
            st.apply_move(mv, cat);
            nodes += 1;
        }

        let raw_eval = if st.ply >= 9 {
            eval_terminal(&st, cat, goal)
        } else {
            eval_heuristic(&st, cat, goal)
        };
        let signed_eval = if st.turn == root_turn {
            raw_eval
        } else {
            -raw_eval
        };
        let diff = score_to_card_diff(signed_eval, goal, st.ply >= 9);
        let norm = (diff / 8.0).clamp(-1.0, 1.0);

        visits[chosen] += 1;
        total_val[chosen] += norm;
    }

    let means = (0..m_count)
        .map(|i| {
            if visits[i] > 0 {
                total_val[i] / (visits[i] as f32)
            } else {
                0.0
            }
        })
        .collect();

    (means, nodes)
}

/// Solve a non-Open (Closed) position using belief-sampled PIMC + early-game SO-ISMCTS + CVaR.
pub fn solve_closed_belief(
    view: &BotView,
    cat: &FastCatalog,
    tt: &mut TranspositionTable,
    config: &SearchConfig,
    stop_flag: Option<Arc<AtomicBool>>,
) -> BeliefSearchOutput {
    let start = Instant::now();
    let remaining = 9u8.saturating_sub(view.ply);

    // Quick check for legal moves (independent of opponent hand).
    let dummy_opp = vec![0u8; usize::from(view.opp_hand_count)];
    let template_state = FastState::from_bot_view_with_opp_hand(view, &dummy_opp);
    let mut root_moves_buf = [FastMove::NONE; 45];
    let root_count = template_state.generate_moves(&mut root_moves_buf);

    if root_count == 0 || remaining == 0 {
        return BeliefSearchOutput {
            lines: Vec::new(),
            nodes: 0,
            elapsed_ms: 0,
            worlds_sampled: 0,
            hashfull_permille: tt.hashfull_permille(),
        };
    }

    let root_moves = &root_moves_buf[..root_count];
    let hand_mask = template_state.hand_mask[usize::from(template_state.turn)];
    let deadline = config
        .movetime_ms
        .map(|ms| start + Duration::from_millis(ms));
    let target_worlds = config.determinizations.max(1);
    let lambda_risk = effective_risk_lambda(view, cat, config);

    let mut rng = Mulberry32::new(config.seed ^ 0x5EED_C105 ^ (u32::from(view.ply) << 16));
    let mut total_nodes = 0u64;

    // Early game (ply <= 2): run SO-ISMCTS first to counter PIMC strategy fusion.
    let ismcts_bonus: Vec<f32> = if view.ply <= 2 && target_worlds >= 8 {
        let ismcts_deadline = config
            .movetime_ms
            .map(|ms| start + Duration::from_millis((ms * 35) / 100));
        let iters = (target_worlds * 6).clamp(32, 360);
        let (means, n) = run_early_so_ismcts(
            view,
            root_moves,
            cat,
            config.goal,
            iters,
            ismcts_deadline,
            stop_flag.as_ref(),
            &mut rng,
        );
        total_nodes += n;
        means
    } else {
        vec![0.0; root_count]
    };

    // Determine search depth per determinized world.
    let world_depth = if view.ply >= 3 {
        // Mid/endgame (<= 6 empty cells): exact or deep PVS solve per world.
        let cap = config.max_depth.unwrap_or(remaining);
        if config.exact_solve {
            remaining
        } else {
            cap.min(remaining).max(1)
        }
    } else {
        // Early game (7..=9 empty cells): depth-limited PIMC (2..=4) for fast multi-world CVaR.
        let cap = config.max_depth.unwrap_or(4);
        cap.clamp(1, 4)
    };

    // Per-root-move accumulators across sampled worlds.
    let mut utilities: Vec<Vec<f32>> = (0..root_count)
        .map(|_| Vec::with_capacity(target_worlds))
        .collect();
    let mut diff_sums = vec![0.0f32; root_count];
    let mut wins = vec![0u32; root_count];
    let mut draws = vec![0u32; root_count];
    let mut losses = vec![0u32; root_count];
    let mut best_pvs: Vec<Vec<MoveAction>> = (0..root_count)
        .map(|i| vec![root_moves[i].to_move_action(hand_mask)])
        .collect();
    let mut best_pv_score = vec![f32::NEG_INFINITY; root_count];

    let mut worlds_completed = 0usize;

    for w_idx in 0..target_worlds {
        // Always complete at least 1 world even under tight time budget.
        if w_idx > 0 {
            if let Some(flag) = &stop_flag
                && flag.load(Ordering::Relaxed)
            {
                break;
            }
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                break;
            }
            if let Some(max_n) = config.max_nodes
                && total_nodes >= max_n
            {
                break;
            }
        }

        let opp_hand = sample_opponent_hand(view, cat, &mut rng);
        let world_state = FastState::from_bot_view_with_opp_hand(view, &opp_hand);

        let world_deadline = if w_idx == 0 { None } else { deadline };
        let (evals, nodes, aborted) = evaluate_world_all_moves(
            &world_state,
            cat,
            tt,
            world_depth,
            config.goal,
            world_deadline,
            stop_flag.clone(),
        );
        total_nodes += nodes;

        if aborted || evals.len() != root_count {
            if w_idx == 0 && !evals.is_empty() {
                // Keep partial first world only if aborted on world 0 (shouldn't happen).
                for (i, ev) in evals.into_iter().enumerate() {
                    utilities[i].push(ev.utility);
                    diff_sums[i] += ev.card_diff;
                    if ev.outcome_sign > 0 {
                        wins[i] += 1;
                    } else if ev.outcome_sign < 0 {
                        losses[i] += 1;
                    } else {
                        draws[i] += 1;
                    }
                    if ev.utility > best_pv_score[i] {
                        best_pv_score[i] = ev.utility;
                        best_pvs[i] = ev.pv;
                    }
                }
                worlds_completed = 1;
            }
            break;
        }

        for (i, ev) in evals.into_iter().enumerate() {
            utilities[i].push(ev.utility);
            diff_sums[i] += ev.card_diff;
            if ev.outcome_sign > 0 {
                wins[i] += 1;
            } else if ev.outcome_sign < 0 {
                losses[i] += 1;
            } else {
                draws[i] += 1;
            }
            if ev.utility > best_pv_score[i] {
                best_pv_score[i] = ev.utility;
                best_pvs[i] = ev.pv;
            }
        }
        worlds_completed += 1;
    }

    // Rank moves by CVaR-adjusted objective (+ SO-ISMCTS prior in early game).
    let mut ranked: Vec<(usize, f32)> = (0..root_count)
        .map(|i| {
            let base_v = risk_adjusted_value(&utilities[i], lambda_risk);
            let prior = if view.ply <= 2 {
                ismcts_bonus[i] * 0.45
            } else {
                0.0
            };
            (i, base_v + prior)
        })
        .collect();

    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let num_pv = config.multipv.max(1).min(root_count);
    let mut lines = Vec::with_capacity(num_pv);

    for (rank_idx, &(m_idx, _)) in ranked.iter().take(num_pv).enumerate() {
        let n = utilities[m_idx].len().max(1);
        let mean_diff = (diff_sums[m_idx] / (n as f32)).clamp(-8.0, 8.0);
        let w = ((wins[m_idx] as u64 * 1000) / n as u64) as u16;
        let d = ((draws[m_idx] as u64 * 1000) / n as u64) as u16;
        let l = 1000u16.saturating_sub(w + d);

        let action = root_moves[m_idx].to_move_action(hand_mask);
        lines.push(MultiPvEntry {
            rank: rank_idx + 1,
            best_move: action,
            score_diff: mean_diff,
            wdl_permille: [w, d, l],
            depth: world_depth,
            exact: false,
            pv: best_pvs[m_idx].clone(),
        });
    }

    BeliefSearchOutput {
        lines,
        nodes: total_nodes,
        elapsed_ms: start.elapsed().as_millis() as u64,
        worlds_sampled: worlds_completed,
        hashfull_permille: tt.hashfull_permille(),
    }
}
