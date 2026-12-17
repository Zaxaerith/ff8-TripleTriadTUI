// SPDX-License-Identifier: GPL-3.0-only
//! Rule-aware static & terminal evaluation, `GoalMode` utility shaping,
//! and Sudden Death carryover evaluation (`eval_sudden_death_carryover`).
//!
//! All evaluation functions are strictly zero-sum from `state.turn`'s perspective
//! to uphold Negamax / PVS sign-negation invariance.

use ttt_core::RuleFlags;

use crate::GoalMode;
use crate::fast_board::{EMPTY_CELL, FastCatalog, FastState, NEIGHBORS, fast_elem_mod};

/// Search infinity bound (strictly above any terminal or heuristic score).
pub const SCORE_INF: i32 = 100_000;
/// Scale factor: `1000` centipoints == `1.0` net card differential.
pub const CARD_SCORE: i32 = 1_000;
/// Win/loss base offset in `GoalMode::WinOnly`.
pub const WIN_ONLY_BASE: i32 = 5_000;
/// Maximum absolute magnitude of Sudden Death carryover score (strictly below a 2-card win `2000`).
pub const SD_CARRYOVER_CAP: i32 = 900;

/// Compute the rare/high-value card ownership differential for `DirectSafe`
/// from `side`'s perspective (strictly zero-sum).
fn direct_card_value(cid: usize, cat: &FastCatalog) -> i32 {
    let lvl = i32::from(cat.level[cid]);
    if cat.is_rare[cid] {
        // Lv8 = 550, Lv9 = 700, Lv10 = 850 (preserving a Lv10 rare is worth ~1.7 net cards).
        400 + (lvl - 7).max(1) * 150
    } else if lvl >= 6 {
        80
    } else {
        lvl * 4
    }
}

/// Net Direct-trade collection value owned by `me` minus owned by `opp` (strictly zero-sum).
pub fn direct_ownership_value_diff(state: &FastState, cat: &FastCatalog) -> i32 {
    let me = state.turn;
    let mut my_val = 0i32;
    let mut opp_val = 0i32;

    let mut occ = state.cells_occ_mask;
    while occ != 0 {
        let cell = occ.trailing_zeros() as usize;
        occ &= occ - 1;
        let cid = usize::from(state.cells_card[cell]);
        let v = direct_card_value(cid, cat);
        if state.cell_owner(cell as u8) == me {
            my_val += v;
        } else {
            opp_val += v;
        }
    }

    for side in 0..2u8 {
        let mut hm = state.hand_mask[usize::from(side)];
        while hm != 0 {
            let slot = hm.trailing_zeros() as usize;
            hm &= hm - 1;
            let cid = usize::from(state.hands[usize::from(side)][slot]);
            let v = direct_card_value(cid, cat);
            if side == me {
                my_val += v;
            } else {
                opp_val += v;
            }
        }
    }

    my_val - opp_val
}

/// Evaluate the strength of a 5-card hand being carried into the next Sudden Death round.
fn sd_hand_strength(cards: &[u8; 5], cat: &FastCatalog) -> i32 {
    let mut total_power = 0i32;
    let mut high_edge_bonus = 0i32;

    // Track best corner combinations (NW: D+R, NE: D+L, SW: U+R, SE: U+L) and max edge per direction.
    let mut best_nw = 0i32;
    let mut best_ne = 0i32;
    let mut best_sw = 0i32;
    let mut best_se = 0i32;
    let mut max_dir = [0i32; 4];

    for &cid in cards {
        if cid == EMPTY_CELL || usize::from(cid) >= cat.ranks.len() {
            continue;
        }
        let u = usize::from(cid);
        let r = cat.ranks[u]; // [Up, Down, Left, Right]
        let up = i32::from(r[0]);
        let down = i32::from(r[1]);
        let left = i32::from(r[2]);
        let right = i32::from(r[3]);

        total_power += up + down + left + right;
        for &rank in &r {
            if rank == 10 {
                high_edge_bonus += 26;
            } else if rank == 9 {
                high_edge_bonus += 12;
            }
        }

        best_nw = best_nw.max(down + right);
        best_ne = best_ne.max(down + left);
        best_sw = best_sw.max(up + right);
        best_se = best_se.max(up + left);

        max_dir[0] = max_dir[0].max(up);
        max_dir[1] = max_dir[1].max(down);
        max_dir[2] = max_dir[2].max(left);
        max_dir[3] = max_dir[3].max(right);
    }

    let corner_comp = (best_nw + best_ne + best_sw + best_se) * 5;
    let dir_coverage = (max_dir[0] + max_dir[1] + max_dir[2] + max_dir[3]) * 6;
    total_power * 7 + high_edge_bonus + corner_comp + dir_coverage
}

/// Evaluate Sudden Death carryover advantage directly from both carried 5-card hands
/// and whether `me` goes first in the next round.
///
/// Returns centipoints clamped to `[-SD_CARRYOVER_CAP, +SD_CARRYOVER_CAP]` (`-0.9..=+0.9` card diff).
pub fn eval_sudden_death_carryover_hands(
    my_cards: &[u8; 5],
    opp_cards: &[u8; 5],
    i_go_first_next: bool,
    cat: &FastCatalog,
) -> i32 {
    let my_str = sd_hand_strength(my_cards, cat);
    let opp_str = sd_hand_strength(opp_cards, cat);
    let first_bonus = if i_go_first_next { 350 } else { -350 };
    ((my_str - opp_str) / 2 + first_bonus).clamp(-SD_CARRYOVER_CAP, SD_CARRYOVER_CAP)
}

/// Collect the 5 cards currently controlled by `side` (board cards + remaining unplayed hand cards).
pub fn collect_controlled_cards(state: &FastState, side: u8) -> ([u8; 5], usize) {
    let mut cards = [EMPTY_CELL; 5];
    let mut len = 0usize;

    let mut occ = state.cells_occ_mask;
    while occ != 0 {
        let cell = occ.trailing_zeros() as usize;
        occ &= occ - 1;
        if state.cell_owner(cell as u8) == side && len < 5 {
            cards[len] = state.cells_card[cell];
            len += 1;
        }
    }

    let mut hm = state.hand_mask[usize::from(side)];
    while hm != 0 {
        let slot = hm.trailing_zeros() as usize;
        hm &= hm - 1;
        if len < 5 {
            cards[len] = state.hands[usize::from(side)][slot];
            len += 1;
        }
    }

    (cards, len)
}

/// Evaluate a `5-5` Sudden Death carryover position from `state.turn`'s perspective.
///
/// Finding 6 (T1): At `ply == 9`, `state.turn` was just flipped after the 9th move,
/// meaning `state.turn` is the second player of the finished round — who is guaranteed
/// to move **first** in the next Sudden Death round (and holds the 1 unplayed hand card).
///
/// Never returns static `0` on an asymmetric carryover: evaluates both 5-card hand
/// strengths, corner/edge complementarity, and next-round first-move tempo.
pub fn eval_sudden_death_carryover(state: &FastState, cat: &FastCatalog) -> i32 {
    let me = state.turn;
    let opp = me ^ 1;
    let (my_cards, _) = collect_controlled_cards(state, me);
    let (opp_cards, _) = collect_controlled_cards(state, opp);

    // At ply == 9, `state.turn` is strictly next round's first player.
    // For non-terminal diagnostic probes (`ply < 9`), determine who will be second player this round:
    // the side with MORE cards in hand (or `state.turn ^ 1` when equal, since `state.turn` plays next
    // and therefore plays the 9th move if remaining plies is odd).
    let rem_plies = 9u8.saturating_sub(state.ply);
    let i_go_first_next = rem_plies.is_multiple_of(2);

    eval_sudden_death_carryover_hands(&my_cards, &opp_cards, i_go_first_next, cat)
}

/// Exact terminal evaluation at `ply == 9` from `state.turn`'s perspective (strictly zero-sum).
pub fn eval_terminal(state: &FastState, cat: &FastCatalog, goal: GoalMode) -> i32 {
    debug_assert_eq!(state.ply, 9);
    let diff = i32::from(state.score_diff_for_turn());
    let sd_active = (state.rules & RuleFlags::SUDDEN_DEATH) != 0;

    match goal {
        GoalMode::WinOnly => {
            if diff > 0 {
                WIN_ONLY_BASE + diff * 100
            } else if diff < 0 {
                -WIN_ONLY_BASE + diff * 100
            } else if sd_active {
                eval_sudden_death_carryover(state, cat)
            } else {
                0
            }
        }
        GoalMode::MaxDiff => {
            if diff == 0 && sd_active {
                eval_sudden_death_carryover(state, cat)
            } else {
                diff * CARD_SCORE
            }
        }
        GoalMode::DirectSafe => {
            let rare_term = direct_ownership_value_diff(state, cat);
            if diff == 0 && sd_active {
                eval_sudden_death_carryover(state, cat) + rare_term / 2
            } else {
                diff * CARD_SCORE + rare_term
            }
        }
    }
}

/// Count how many empty cells allow `attacker_side` to immediately trigger Same or Plus
/// against at least one card owned by `attacker_side ^ 1` using a card currently in `attacker_side`'s hand.
fn count_special_threats(state: &FastState, attacker_side: u8, cat: &FastCatalog) -> i32 {
    let rules = state.rules;
    let has_same = (rules & RuleFlags::SAME) != 0;
    let has_plus = (rules & RuleFlags::PLUS) != 0;
    if !has_same && !has_plus {
        return 0;
    }

    let same_wall = has_same && (rules & RuleFlags::SAME_WALL) != 0;
    let defender = attacker_side ^ 1;
    let hand_mask = state.hand_mask[usize::from(attacker_side)];
    if hand_mask == 0 {
        return 0;
    }

    let mut empty = (!state.cells_occ_mask) & 0x01FF;
    let mut threats = 0i32;

    while empty != 0 {
        let cell = empty.trailing_zeros() as usize;
        empty &= empty - 1;

        // Gather occupied neighbors and check if at least one belongs to defender.
        let mut occ_nbrs = 0u8;
        let mut def_nbrs = 0u8;
        let mut wall_count = 0u8;
        let mut nbr_rank = [0u8; 4];
        let mut nbr_is_def = [false; 4];
        let mut nbr_present = [false; 4];

        for dir in 0..4usize {
            let nbr = NEIGHBORS[cell][dir];
            if nbr == EMPTY_CELL {
                wall_count += 1;
            } else if (state.cells_occ_mask & (1u16 << nbr)) != 0 {
                occ_nbrs += 1;
                nbr_present[dir] = true;
                let cid = usize::from(state.cells_card[usize::from(nbr)]);
                nbr_rank[dir] = cat.ranks[cid][dir ^ 1];
                if state.cell_owner(nbr) == defender {
                    nbr_is_def[dir] = true;
                    def_nbrs += 1;
                }
            }
        }

        if def_nbrs == 0 {
            continue;
        }
        if occ_nbrs < 2 && !(same_wall && occ_nbrs + wall_count >= 2) {
            continue;
        }

        // Check if any card in attacker's hand triggers Same or Plus capturing a defender card.
        let mut hm = hand_mask;
        let mut cell_threatened = false;
        while hm != 0 {
            let slot = hm.trailing_zeros() as usize;
            hm &= hm - 1;
            let cid = usize::from(state.hands[usize::from(attacker_side)][slot]);
            let r = cat.ranks[cid];

            if has_same {
                let mut matches = 0u8;
                let mut can_hit_def = false;
                for dir in 0..4usize {
                    if nbr_present[dir] {
                        if r[dir] == nbr_rank[dir] {
                            matches += 1;
                            if nbr_is_def[dir] {
                                can_hit_def = true;
                            }
                        } else if state.profile == 0 && nbr_is_def[dir] && r[dir] >= nbr_rank[dir] {
                            can_hit_def = true;
                        }
                    } else if same_wall && NEIGHBORS[cell][dir] == EMPTY_CELL && r[dir] == 10 {
                        matches += 1;
                    }
                }
                if matches >= 2 && can_hit_def {
                    cell_threatened = true;
                    break;
                }
            }

            if has_plus && occ_nbrs >= 2 {
                let mut sums = [0u8; 4];
                let mut sum_cnt = [0u8; 21];
                let mut hit = false;
                for dir in 0..4usize {
                    if nbr_present[dir] {
                        let s = r[dir] + nbr_rank[dir];
                        sums[dir] = s;
                        sum_cnt[usize::from(s)] += 1;
                    }
                }
                for dir in 0..4usize {
                    if nbr_present[dir] && nbr_is_def[dir] && sum_cnt[usize::from(sums[dir])] >= 2 {
                        hit = true;
                        break;
                    }
                }
                if hit {
                    cell_threatened = true;
                    break;
                }
            }
        }

        if cell_threatened {
            threats += 1;
        }
    }

    threats
}

/// Non-terminal rule-aware static evaluation from `state.turn`'s perspective (strictly zero-sum).
pub fn eval_heuristic(state: &FastState, cat: &FastCatalog, goal: GoalMode) -> i32 {
    if state.ply >= 9 {
        return eval_terminal(state, cat, goal);
    }

    let me = state.turn;
    let opp = me ^ 1;
    let rules = state.rules;

    // 1. Current card control differential.
    let diff = i32::from(state.score_diff_for_turn());
    let mut score = diff * 720;

    // 2. Exposed-edge strength / vulnerability on occupied board cells.
    let mut edge_score = 0i32;
    let mut occ = state.cells_occ_mask;
    while occ != 0 {
        let cell = occ.trailing_zeros() as usize;
        occ &= occ - 1;

        let cid = usize::from(state.cells_card[cell]);
        let elem_mod = fast_elem_mod(rules, cat.elem[cid], state.cell_elem[cell]);
        let owner = state.cell_owner(cell as u8);
        let sign = if owner == me { 1 } else { -1 };

        let mut cell_exposed = 0i32;
        for dir in 0..4usize {
            let nbr = NEIGHBORS[cell][dir];
            if nbr != EMPTY_CELL && (state.cells_occ_mask & (1u16 << nbr)) == 0 {
                let eff = i32::from(cat.ranks[cid][dir]) + i32::from(elem_mod);
                // Center around rank 5.5; weak exposed edges (<= 3) incur extra vulnerability penalty.
                let val = (eff - 5) * 36 - if eff <= 3 { (4 - eff) * 24 } else { 0 };
                cell_exposed += val;
            }
        }
        // Locked cards (0 exposed edges) are rock-solid points.
        if cell_exposed == 0 {
            edge_score += sign * 110;
        } else {
            edge_score += sign * cell_exposed;
        }
    }
    score += edge_score;

    // 3. Elemental hand-tile synergy (bonus for holding cards matching remaining empty elemental tiles).
    if (rules & RuleFlags::ELEMENTAL) != 0 {
        let mut elem_bonus = 0i32;
        let mut empty = (!state.cells_occ_mask) & 0x01FF;
        while empty != 0 {
            let cell = empty.trailing_zeros() as usize;
            empty &= empty - 1;
            let ce = state.cell_elem[cell];
            if ce == 0 {
                continue;
            }
            let mut my_matches = 0i32;
            let mut hm = state.hand_mask[usize::from(me)];
            while hm != 0 {
                let s = hm.trailing_zeros() as usize;
                hm &= hm - 1;
                if cat.elem[usize::from(state.hands[usize::from(me)][s])] == ce {
                    my_matches += 1;
                }
            }
            let mut opp_matches = 0i32;
            let mut ohm = state.hand_mask[usize::from(opp)];
            while ohm != 0 {
                let s = ohm.trailing_zeros() as usize;
                ohm &= ohm - 1;
                if cat.elem[usize::from(state.hands[usize::from(opp)][s])] == ce {
                    opp_matches += 1;
                }
            }
            elem_bonus += (my_matches - opp_matches) * 70;
        }
        score += elem_bonus;
    }

    // 4. Same / Plus trap awareness on empty cells.
    if (rules & (RuleFlags::SAME | RuleFlags::PLUS)) != 0 {
        let my_threats = count_special_threats(state, me, cat);
        let opp_threats = count_special_threats(state, opp, cat);
        score += (my_threats - opp_threats) * 210;
    }

    // 5. Remaining hand average strength (zero-sum).
    let hand_avg_power = |side: u8| -> i32 {
        let mut hm = state.hand_mask[usize::from(side)];
        let cnt = hm.count_ones() as i32;
        if cnt == 0 {
            return 0;
        }
        let mut sum = 0i32;
        while hm != 0 {
            let s = hm.trailing_zeros() as usize;
            hm &= hm - 1;
            sum += i32::from(cat.power[usize::from(state.hands[usize::from(side)][s])]);
        }
        (sum * 16) / cnt
    };
    score += hand_avg_power(me) - hand_avg_power(opp);

    // 6. DirectSafe rare-card protection term.
    if goal == GoalMode::DirectSafe {
        score += direct_ownership_value_diff(state, cat) / 2;
    }

    // 7. Side-to-move initiative tempo.
    score += 75;

    // Keep non-terminal heuristic strictly inside terminal win/loss bands.
    match goal {
        GoalMode::WinOnly => score.clamp(-(WIN_ONLY_BASE - 500), WIN_ONLY_BASE - 500),
        GoalMode::MaxDiff | GoalMode::DirectSafe => score.clamp(-7_500, 7_500),
    }
}

/// Lightweight 1-ply greedy evaluation used exclusively by `AiDifficulty::Novice`
/// (ignores Same/Plus trap lookahead and Sudden Death carryover).
pub fn eval_novice_1ply(state: &FastState, cat: &FastCatalog) -> i32 {
    let me = state.turn;
    let diff = i32::from(state.score_diff_for_turn());
    let mut score = diff * 1000;

    // Mild exposed-edge preference only.
    let mut occ = state.cells_occ_mask;
    while occ != 0 {
        let cell = occ.trailing_zeros() as usize;
        occ &= occ - 1;
        let cid = usize::from(state.cells_card[cell]);
        let sign = if state.cell_owner(cell as u8) == me {
            1
        } else {
            -1
        };
        for dir in 0..4usize {
            let nbr = NEIGHBORS[cell][dir];
            if nbr != EMPTY_CELL && (state.cells_occ_mask & (1u16 << nbr)) == 0 {
                score += sign * (i32::from(cat.ranks[cid][dir]) - 5) * 15;
            }
        }
    }
    score
}

/// Convert an internal search score into a human/TTI net card differential (`-8.0..=+8.0`).
pub fn score_to_card_diff(score: i32, goal: GoalMode, exact: bool) -> f32 {
    let raw = match goal {
        GoalMode::WinOnly => {
            if exact {
                if score >= WIN_ONLY_BASE {
                    ((score - WIN_ONLY_BASE) as f32) / 100.0
                } else if score <= -WIN_ONLY_BASE {
                    ((score + WIN_ONLY_BASE) as f32) / 100.0
                } else {
                    0.0
                }
            } else {
                (score as f32) / (CARD_SCORE as f32)
            }
        }
        GoalMode::MaxDiff | GoalMode::DirectSafe => (score as f32) / (CARD_SCORE as f32),
    };
    raw.clamp(-8.0, 8.0)
}

/// Convert a search score into `[win, draw, loss]` permille values summing strictly to `1000`.
pub fn score_to_wdl_permille(score: i32, goal: GoalMode, exact: bool) -> [u16; 3] {
    if exact {
        return match goal {
            GoalMode::WinOnly => {
                if score >= WIN_ONLY_BASE {
                    [1000, 0, 0]
                } else if score <= -WIN_ONLY_BASE {
                    [0, 0, 1000]
                } else {
                    [0, 1000, 0]
                }
            }
            GoalMode::MaxDiff => {
                if score >= CARD_SCORE {
                    [1000, 0, 0]
                } else if score <= -CARD_SCORE {
                    [0, 0, 1000]
                } else {
                    [0, 1000, 0]
                }
            }
            GoalMode::DirectSafe => {
                if score >= CARD_SCORE {
                    [1000, 0, 0]
                } else if score <= -CARD_SCORE {
                    [0, 0, 1000]
                } else {
                    [0, 1000, 0]
                }
            }
        };
    }

    // Smooth logistic heuristic WDL approximation for non-exact searches.
    let diff = score_to_card_diff(score, goal, false);
    let win_prob = 1.0 / (1.0 + (-diff * 0.85).exp());
    let draw_prob = (0.35 * (-diff * diff * 0.45).exp()).min(0.45);
    let scale = (1.0 - draw_prob).max(0.0);
    let w = ((win_prob * scale) * 1000.0).round().clamp(0.0, 1000.0) as u16;
    let d = (draw_prob * 1000.0).round().clamp(0.0, (1000 - w) as f32) as u16;
    let l = 1000u16.saturating_sub(w + d);
    [w, d, l]
}
