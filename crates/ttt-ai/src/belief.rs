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
        if id < CARD_COUNT && (cat.is_rare[id] || id >= usize::from(ttt_core::FIRST_RARE_CARD_ID)) {
            used[id] = true;
        }
    }
    for &cid in &view.my_hand {
        let id = usize::from(cid);
        if id < CARD_COUNT && (cat.is_rare[id] || id >= usize::from(ttt_core::FIRST_RARE_CARD_ID)) {
            used[id] = true;
        }
    }
    for cid in view.opp_known_cards.iter().flatten() {
        let id = usize::from(*cid);
        if id < CARD_COUNT && (cat.is_rare[id] || id >= usize::from(ttt_core::FIRST_RARE_CARD_ID)) {
            used[id] = true;
        }
    }

    used
}

// Candidate prior times a smoothed likelihood from publicly revealed cards.
// Three prior pseudo-observations keep a small sample from dominating the level estimate.
pub fn opponent_card_weights(view: &BotView, cat: &FastCatalog) -> [u32; CARD_COUNT] {
    let forbidden = observable_used_rares(view, cat);
    let prior = view.opp_pool_prior.as_ref();
    let prior_center = prior.filter(|p| !p.allowed_levels.is_empty()).map_or_else(
        || {
            if view.my_hand.is_empty() {
                4.0
            } else {
                view.my_hand
                    .iter()
                    .map(|&id| f32::from(cat.level[usize::from(id)]))
                    .sum::<f32>()
                    / view.my_hand.len() as f32
            }
        },
        |p| {
            p.allowed_levels
                .iter()
                .map(|&level| f32::from(level))
                .sum::<f32>()
                / p.allowed_levels.len() as f32
        },
    );
    // Original ownership identifies the player who placed a card in round zero.
    // After Sudden Death it refers to pre-match ownership, so use the known hand instead.
    let observed = view
        .board
        .iter()
        .flatten()
        .filter(|cell| view.sudden_death_round == 0 && cell.initial_owner == view.side.flip())
        .map(|cell| cell.card_id)
        .chain(view.opp_known_cards.iter().flatten().copied());
    let mut count = 0.0;
    let mut levels = 0.0;
    let mut ranks = 0.0;
    for id in observed {
        count += 1.0;
        levels += f32::from(cat.level[usize::from(id)]);
        ranks += cat.ranks[usize::from(id)]
            .iter()
            .map(|&rank| f32::from(rank))
            .sum::<f32>();
    }
    let observed_level = if count > 0.0 {
        levels / count
    } else {
        prior_center
    };
    // Rank evidence is an additional gentle adjustment within each level.
    let board_strength = (3.0 * (12.0 + 2.0 * prior_center) + ranks) / (3.0 + count);
    let empty = f32::from(9u8.saturating_sub(view.ply)).max(1.0);
    std::array::from_fn(|id| {
        if forbidden[id] || cat.excluded_from_npc_tier[id] {
            return 0;
        }
        let rare = cat.is_rare[id] || id >= usize::from(ttt_core::FIRST_RARE_CARD_ID);
        let level = cat.level[id];
        let base = if let Some(p) = prior {
            if rare {
                if !p.possible_rare_cards.contains(&(id as CardId)) {
                    return 0;
                }
                24.0
            } else if p.allowed_levels.contains(&level)
                || (p.allowed_levels.is_empty() && level <= 7)
            {
                16.0
            } else {
                return 0;
            }
        } else {
            let weight = (18.0 - (f32::from(level) - prior_center).abs() * 3.0).max(2.0);
            if rare && prior_center < 7.0 {
                weight / 4.0
            } else {
                weight
            }
        };
        let level_likelihood = (1.0
            + count / (count + 3.0) * (0.5 - (f32::from(level) - observed_level).abs() / 9.0))
            .max(0.5);
        let rank_sum = cat.ranks[id]
            .iter()
            .map(|&rank| f32::from(rank))
            .sum::<f32>();
        let strength_likelihood =
            1.0 + count / (count + 3.0) * (0.2 - (rank_sum - board_strength).abs() / 80.0);
        let matches = view
            .board
            .iter()
            .zip(view.cell_elements)
            .filter(|(cell, elem)| {
                cell.is_none() && *elem != ttt_core::Element::None && *elem as u8 == cat.elem[id]
            })
            .count() as f32;
        let element_likelihood = 1.0 + 0.1 * matches / empty;
        (base * level_likelihood * strength_likelihood * element_likelihood * 16.0)
            .round()
            .max(1.0) as u32
    })
}

/// Sample remaining opponent slots using only the observable prior and likelihood.
pub fn sample_opponent_hand(
    view: &BotView,
    cat: &FastCatalog,
    rng: &mut Mulberry32,
) -> Vec<CardId> {
    let mut weights = opponent_card_weights(view, cat);
    let mut hand = Vec::with_capacity(usize::from(view.opp_hand_count));
    for &known in &view.opp_known_cards {
        if let Some(id) = known {
            let index = usize::from(id);
            weights[index] = if view.opp_pool_prior.is_some() {
                0
            } else {
                weights[index] / 3
            };
        }
    }
    for slot in 0..usize::from(view.opp_hand_count) {
        if let Some(id) = view.opp_known_cards.get(slot).copied().flatten() {
            hand.push(id);
            continue;
        }
        let total: u32 = weights.iter().sum();
        let mut roll = rng.gen_range_u32(total);
        let index = weights
            .iter()
            .position(|&weight| {
                if roll < weight {
                    true
                } else {
                    roll -= weight;
                    false
                }
            })
            .expect("positive total weight must select a card");
        hand.push(index as CardId);
        if view.opp_pool_prior.is_some()
            || cat.is_rare[index]
            || index >= usize::from(ttt_core::FIRST_RARE_CARD_ID)
        {
            weights[index] = 0;
        } else {
            weights[index] = (weights[index] / 3).max(1);
        }
    }
    hand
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
    // Generate all world seeds before time-dependent work or thread scheduling.
    let world_seeds: Vec<u64> = (0..target_worlds).map(|_| rng.next_u64()).collect();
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

    let worker_count = if target_worlds >= 4 {
        config.threads.clamp(1, 16).min(target_worlds)
    } else {
        1
    };
    // The same per-world table capacity and isolated generation are used for every
    // worker count. Cap private tables so Threads does not multiply a large Hash setting.
    let table_capacity = tt.len().min(1 << 18);
    let evaluate_worker = |worker_index: usize| {
        let mut table = TranspositionTable::with_capacity_pow2(table_capacity);
        let mut worlds = Vec::new();
        let mut worker_nodes = 0u64;
        // Strided assignment balances the worlds and prioritizes the earliest indices.
        for index in (worker_index..target_worlds).step_by(worker_count) {
            if index > 0
                && (stop_flag
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Relaxed))
                    || deadline.is_some_and(|dl| Instant::now() >= dl)
                    || config.max_nodes.is_some_and(|limit| worker_nodes >= limit))
            {
                break;
            }
            let seed = world_seeds[index];
            let mut world_rng = Mulberry32::new((seed as u32) ^ ((seed >> 32) as u32));
            let opp_hand = sample_opponent_hand(view, cat, &mut world_rng);
            let world_state = FastState::from_bot_view_with_opp_hand(view, &opp_hand);
            // World zero guarantees a full set of legal root evaluations even under a tiny budget.
            let (evals, nodes, aborted) = evaluate_world_all_moves(
                &world_state,
                cat,
                &mut table,
                world_depth,
                config.goal,
                if index == 0 { None } else { deadline },
                if index == 0 { None } else { stop_flag.clone() },
            );
            worker_nodes += nodes;
            worlds.push((index, evals, nodes, aborted));
            if aborted {
                break;
            }
        }
        (worlds, table.hashfull_permille())
    };

    let outputs = if worker_count == 1 {
        vec![evaluate_worker(0)]
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..worker_count)
                .map(|index| scope.spawn(move || evaluate_worker(index)))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("PIMC worker panicked"))
                .collect()
        })
    };
    let mut hashfull_permille = 0;
    let mut worlds = Vec::with_capacity(target_worlds);
    for (worker_worlds, hashfull) in outputs {
        hashfull_permille = hashfull_permille.max(hashfull);
        worlds.extend(worker_worlds);
    }
    worlds.sort_unstable_by_key(|world| world.0);

    // Commit only the contiguous prefix of complete worlds, in index order.
    // This fixes float accumulation, CVaR tie order and PV selection across thread counts.
    let mut worlds_completed = 0usize;
    let mut prefix_nodes = total_nodes;
    for (index, evals, nodes, aborted) in worlds {
        total_nodes += nodes;
        if index != worlds_completed
            || aborted
            || evals.len() != root_count
            || (index > 0 && config.max_nodes.is_some_and(|limit| prefix_nodes >= limit))
        {
            continue;
        }
        prefix_nodes += nodes;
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
        hashfull_permille,
    }
}
