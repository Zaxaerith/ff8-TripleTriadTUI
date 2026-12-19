// SPDX-License-Identifier: GPL-3.0-only
//! Pure deterministic Triple Triad rules engine faithful to PS1 `SLUS-008.92`
//! (`RuleProfile::Ps1Canonical`) with optional `RuleProfile::ModernStrict`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::{CARD_COUNT, CardCatalog, FIRST_RARE_CARD_ID, PUPU_CARD_ID};
use crate::rng::Mulberry32;
use crate::state::{
    BoardCell, CaptureCause, FlipEvent, MatchError, MatchOutcome, MatchPhase, MatchState,
    SpecialBanner,
};
use crate::types::{CardId, CellIdx, Dir, Element, Owner, RuleFlags, RuleProfile, TradeRule};

/// Errors produced by rule helpers (Random draw, NPC hand deal, Trade settlement).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RuleError {
    #[error("insufficient owned cards ({available}) to draw a 5-card Random hand")]
    InsufficientOwnedCards { available: usize },
    #[error("NPC level mask {level_mask:#04x} cannot supply enough unique non-PuPu cards")]
    InsufficientNpcCardPool { level_mask: u8 },
    #[error("match is not finished; trade settlement requires a completed match")]
    MatchNotFinished,
    #[error("expected {expected} chosen trade card slot(s), got {actual}")]
    InvalidTradeSelectionCount { expected: usize, actual: usize },
    #[error("trade selection slot {slot} is out of range (0..{max})")]
    TradeSlotOutOfRange { slot: usize, max: usize },
    #[error("duplicate trade selection slot {slot}")]
    DuplicateTradeSlot { slot: usize },
}

/// Output of resolving a single placement on a `3×3` board (excluding hand/turn bookkeeping).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementOutcome {
    pub element_mod: i8,
    pub triggered_same: bool,
    pub triggered_plus: bool,
    pub same_wall_used: bool,
    pub initial_flips: Vec<FlipEvent>,
    pub combo_waves: Vec<Vec<FlipEvent>>,
}

impl PlacementOutcome {
    /// Neutral, board-preserving outcome used when a placement request is rejected
    /// by [`try_resolve_placement`] (defensive anti-crash path).
    #[inline]
    pub const fn noop() -> Self {
        Self {
            element_mod: 0,
            triggered_same: false,
            triggered_plus: false,
            same_wall_used: false,
            initial_flips: Vec::new(),
            combo_waves: Vec::new(),
        }
    }

    /// Whether this outcome is a rejected no-op ([`Self::noop`]).
    #[inline]
    pub fn is_noop(&self) -> bool {
        self.element_mod == 0
            && !self.triggered_same
            && !self.triggered_plus
            && !self.same_wall_used
            && self.initial_flips.is_empty()
            && self.combo_waves.is_empty()
    }

    /// PS1 visual banner priority: `Same` takes precedence over `Plus`.
    #[inline]
    pub const fn banner(&self) -> Option<SpecialBanner> {
        if self.triggered_same {
            Some(SpecialBanner::Same)
        } else if self.triggered_plus {
            Some(SpecialBanner::Plus)
        } else {
            None
        }
    }
}

/// Single post-match card ownership transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TradeTransfer {
    pub card_id: CardId,
    pub from: Owner,
    pub to: Owner,
}

/// Complete post-match trade settlement result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeSettlement {
    pub rule: TradeRule,
    pub no_claim: bool,
    pub transfers: Vec<TradeTransfer>,
}

impl TradeSettlement {
    /// Cards gained by `side`.
    pub fn gained_by(&self, side: Owner) -> Vec<CardId> {
        self.transfers
            .iter()
            .filter(|t| t.to == side)
            .map(|t| t.card_id)
            .collect()
    }

    /// Cards lost by `side`.
    pub fn lost_by(&self, side: Owner) -> Vec<CardId> {
        self.transfers
            .iter()
            .filter(|t| t.from == side)
            .map(|t| t.card_id)
            .collect()
    }
}

/// Generate the 9-cell Elemental grid using PS1 `resetTriadBoard` (`be_object2.c:1075-1083`).
///
/// Finding 1 (T1): Each of the 9 cells rolls independently (`rand % 100 < 30`)
/// with uniform 1-of-8 element selection; there is NO 4-tile cap.
pub fn generate_elements(rules: RuleFlags, rng: &mut Mulberry32) -> [Element; 9] {
    if !rules.has(RuleFlags::ELEMENTAL) {
        return [Element::None; 9];
    }
    let mut elements = [Element::None; 9];
    for slot in &mut elements {
        if rng.gen_range_u32(100) < 30 {
            let idx = rng.gen_range_usize(Element::PS1_BIT_ORDER.len());
            *slot = Element::PS1_BIT_ORDER[idx];
        }
    }
    elements
}

/// Compute Elemental modifier (`-1`, `0`, or `+1`) for `card_elem` placed on `cell_elem`.
///
/// Finding 2 (T1): Neutral cells yield `0`; matching elements yield `+1`;
/// mismatched elements (including `Element::None` cards on an elemental cell) yield `-1`.
#[inline]
pub const fn element_modifier(rules: RuleFlags, card_elem: Element, cell_elem: Element) -> i8 {
    if !rules.has(RuleFlags::ELEMENTAL) || matches!(cell_elem, Element::None) {
        return 0;
    }
    if (card_elem as u8) == (cell_elem as u8) {
        1
    } else {
        -1
    }
}

/// Draw a 5-card Random hand matching PS1 `buildRandomOwnedHand` (`be_object3.c:778-799`).
///
/// Finding 7 (T1): Draws uniformly over distinct owned card IDs (`rand % 110`,
/// retry if `temp_count[id] == 0`), NOT weighted by copy count. Duplicate cards are
/// permitted when the player owns 2+ copies of that card.
pub fn draw_random_owned_hand(
    owned_counts: &[u16; CARD_COUNT],
    rng: &mut Mulberry32,
) -> Result<[CardId; 5], RuleError> {
    let total: usize = owned_counts.iter().map(|&c| usize::from(c)).sum();
    if total < 5 {
        return Err(RuleError::InsufficientOwnedCards { available: total });
    }

    let mut temp = *owned_counts;
    let mut hand = [0u8; 5];
    let mut drawn = 0usize;
    while drawn < 5 {
        let id = rng.gen_range_usize(CARD_COUNT);
        if temp[id] > 0 {
            temp[id] -= 1;
            hand[drawn] = id as CardId;
            drawn += 1;
        }
    }
    Ok(hand)
}

/// Deal a 5-card NPC hand matching PS1 `dealRarityHand` (`be_object3.c:700-765`).
///
/// Finding 7 (T1): Scans `rare_card_ids` (`>= 77`) against `initial_rare_threshold`
/// (halving `threshold >>= 1` on each hit), then fills remaining slots uniformly
/// from `level_mask` (bits 0..7 -> Lv1..Lv7), excluding PuPu (`id == 47`) and duplicates.
pub fn deal_npc_hand(
    catalog: &CardCatalog,
    rare_card_ids: &[CardId],
    level_mask: u8,
    initial_rare_threshold: u8,
    rng: &mut Mulberry32,
) -> Result<[CardId; 5], RuleError> {
    let mut hand: Vec<CardId> = Vec::with_capacity(5);
    let mut threshold = initial_rare_threshold;

    for &rare_id in rare_card_ids {
        if hand.len() >= 5 {
            break;
        }
        if rare_id < FIRST_RARE_CARD_ID
            || usize::from(rare_id) >= CARD_COUNT
            || hand.contains(&rare_id)
        {
            continue;
        }
        if threshold > 0 && rng.gen_range_u32(100) < u32::from(threshold) {
            hand.push(rare_id);
            threshold >>= 1;
        }
    }

    let mut pool: Vec<CardId> = catalog
        .cards()
        .iter()
        .filter(|c| {
            c.level >= 1
                && c.level <= 7
                && (level_mask & (1u8 << (c.level - 1))) != 0
                && c.id != PUPU_CARD_ID
                && !c.excluded_from_npc_tier
                && !hand.contains(&c.id)
        })
        .map(|c| c.id)
        .collect();

    let needed = 5 - hand.len();
    if pool.len() < needed {
        return Err(RuleError::InsufficientNpcCardPool { level_mask });
    }

    for _ in 0..needed {
        let pick = rng.gen_range_usize(pool.len());
        hand.push(pool.swap_remove(pick));
    }

    Ok([hand[0], hand[1], hand[2], hand[3], hand[4]])
}

/// Checked, panic-free variant of [`resolve_placement`].
///
/// Rejects (leaving `board` completely untouched) when `cell >= 9`, when
/// `board[cell]` is already occupied, or when `card_id` is outside `0..110`.
/// Every valid placement produces exactly the same outcome as the historical
/// `resolve_placement` implementation.
#[allow(clippy::too_many_arguments)]
pub fn try_resolve_placement(
    board: &mut [Option<BoardCell>; 9],
    cell_elements: &[Element; 9],
    rules: RuleFlags,
    profile: RuleProfile,
    actor: Owner,
    initial_owner: Owner,
    card_id: CardId,
    cell: CellIdx,
    catalog: &CardCatalog,
) -> Result<PlacementOutcome, MatchError> {
    if usize::from(cell) >= 9 {
        return Err(MatchError::InvalidCell(cell));
    }
    if board[usize::from(cell)].is_some() {
        return Err(MatchError::CellOccupied(cell));
    }
    if usize::from(card_id) >= CARD_COUNT || catalog.get(card_id).is_none() {
        return Err(MatchError::InvalidCardId(card_id));
    }
    Ok(resolve_placement_unchecked(
        board,
        cell_elements,
        rules,
        profile,
        actor,
        initial_owner,
        card_id,
        cell,
        catalog,
    ))
}

/// Place a card onto `board[cell]` and execute PS1 / ModernStrict capture & Combo resolution.
///
/// Defensive hardening: this is the historical infallible entry point, but it
/// no longer panics on malformed arguments (for example a UI argument-order
/// slip passing a card id as the cell). Out-of-range `cell`/`card_id`, or an
/// already-occupied target cell, leave the board untouched and return
/// [`PlacementOutcome::noop`]. Callers that need explicit error reporting should
/// use [`try_resolve_placement`] instead.
#[allow(clippy::too_many_arguments)]
pub fn resolve_placement(
    board: &mut [Option<BoardCell>; 9],
    cell_elements: &[Element; 9],
    rules: RuleFlags,
    profile: RuleProfile,
    actor: Owner,
    initial_owner: Owner,
    card_id: CardId,
    cell: CellIdx,
    catalog: &CardCatalog,
) -> PlacementOutcome {
    try_resolve_placement(
        board,
        cell_elements,
        rules,
        profile,
        actor,
        initial_owner,
        card_id,
        cell,
        catalog,
    )
    .unwrap_or_else(|_| PlacementOutcome::noop())
}

/// Inner unchecked engine. Callers must guarantee `cell < 9`, `board[cell].is_none()`,
/// and `card_id < 110` (enforced by [`try_resolve_placement`]).
#[allow(clippy::too_many_arguments)]
fn resolve_placement_unchecked(
    board: &mut [Option<BoardCell>; 9],
    cell_elements: &[Element; 9],
    rules: RuleFlags,
    profile: RuleProfile,
    actor: Owner,
    initial_owner: Owner,
    card_id: CardId,
    cell: CellIdx,
    catalog: &CardCatalog,
) -> PlacementOutcome {
    let placed_card = catalog.card(card_id);
    let element_mod =
        element_modifier(rules, placed_card.element, cell_elements[usize::from(cell)]);

    board[usize::from(cell)] = Some(BoardCell {
        card_id,
        owner: actor,
        initial_owner,
    });

    let mut captured: [Option<CaptureCause>; 9] = [None; 9];
    let mut captured_from_dir: [u8; 9] = [0; 9];
    let mut special_captured: [bool; 9] = [false; 9];
    let mut capture_order: Vec<CellIdx> = Vec::with_capacity(4);

    let mut mark_capture =
        |nbr_idx: CellIdx, from_dir: Dir, cause: CaptureCause, is_special: bool| {
            let idx = usize::from(nbr_idx);
            if is_special {
                special_captured[idx] = true;
            }
            if captured[idx].is_none() {
                captured[idx] = Some(cause);
                captured_from_dir[idx] = from_dir.as_u8();
                capture_order.push(nbr_idx);
            }
        };

    // 1. applySameRule (raw ranks only; ignores element_mod).
    let mut triggered_same = false;
    let mut same_wall_used = false;
    if rules.has(RuleFlags::SAME) {
        let same_wall_active = rules.same_wall_active();
        let mut non_wall_matches: u8 = 0;
        let mut wall_matches: u8 = 0;

        for dir in Dir::ALL {
            let my_raw = placed_card.rank(dir);
            match dir.neighbor(cell) {
                Some(nbr_idx) => {
                    if let Some(nbr) = board[usize::from(nbr_idx)] {
                        let nbr_raw = catalog.card(nbr.card_id).rank(dir.opposite());
                        if my_raw == nbr_raw {
                            non_wall_matches += 1;
                        }
                    }
                }
                None => {
                    if same_wall_active && my_raw == 10 {
                        wall_matches += 1;
                    }
                }
            }
        }

        if non_wall_matches + wall_matches >= 2 {
            for dir in Dir::ALL {
                if let Some(nbr_idx) = dir.neighbor(cell)
                    && let Some(nbr) = board[usize::from(nbr_idx)]
                    && nbr.owner != actor
                {
                    let my_raw = placed_card.rank(dir);
                    let nbr_raw = catalog.card(nbr.card_id).rank(dir.opposite());
                    let is_capture = match profile {
                        // Finding 3 (T1): PS1 skips only `mySide < nbrOppSide`, so `>=` captures!
                        RuleProfile::Ps1Canonical => my_raw >= nbr_raw,
                        RuleProfile::ModernStrict => my_raw == nbr_raw,
                    };
                    if is_capture {
                        triggered_same = true;
                        mark_capture(nbr_idx, dir.opposite(), CaptureCause::Same, true);
                    }
                }
            }
            same_wall_used = triggered_same && non_wall_matches < 2;
        }
    }

    // 2. applyPlusRule (raw ranks only; ignores element_mod; runs even if Same triggered).
    let mut triggered_plus = false;
    if rules.has(RuleFlags::PLUS) {
        let mut sum_counts = [0u8; 21];
        let mut dir_entries: [Option<(CellIdx, Owner, u8)>; 4] = [None; 4];
        let mut max_count: u8 = 0;
        let mut winning_sum: u8 = 0;

        for (d_i, dir) in Dir::ALL.into_iter().enumerate() {
            if let Some(nbr_idx) = dir.neighbor(cell)
                && let Some(nbr) = board[usize::from(nbr_idx)]
            {
                let sum = placed_card.rank(dir) + catalog.card(nbr.card_id).rank(dir.opposite());
                dir_entries[d_i] = Some((nbr_idx, nbr.owner, sum));
                sum_counts[usize::from(sum)] += 1;
                // Finding 4 (T1): PS1 updates winningSum only on strict `count > maxCount`
                // in fixed UP, DOWN, LEFT, RIGHT order.
                if sum_counts[usize::from(sum)] > max_count {
                    max_count = sum_counts[usize::from(sum)];
                    winning_sum = sum;
                }
            }
        }

        match profile {
            RuleProfile::Ps1Canonical => {
                if max_count >= 2 {
                    for (d_i, dir) in Dir::ALL.into_iter().enumerate() {
                        if let Some((nbr_idx, nbr_owner, sum)) = dir_entries[d_i]
                            && nbr_owner != actor
                            && sum == winning_sum
                        {
                            triggered_plus = true;
                            mark_capture(nbr_idx, dir.opposite(), CaptureCause::Plus, true);
                        }
                    }
                }
            }
            RuleProfile::ModernStrict => {
                for (d_i, dir) in Dir::ALL.into_iter().enumerate() {
                    if let Some((nbr_idx, nbr_owner, sum)) = dir_entries[d_i]
                        && nbr_owner != actor
                        && sum_counts[usize::from(sum)] >= 2
                    {
                        triggered_plus = true;
                        mark_capture(nbr_idx, dir.opposite(), CaptureCause::Plus, true);
                    }
                }
            }
        }
    }

    // 3. applyBasicCapture (effective values in 0..=11, unclamped).
    for dir in Dir::ALL {
        if let Some(nbr_idx) = dir.neighbor(cell)
            && let Some(nbr) = board[usize::from(nbr_idx)]
            && nbr.owner != actor
        {
            let nbr_card = catalog.card(nbr.card_id);
            let nbr_mod =
                element_modifier(rules, nbr_card.element, cell_elements[usize::from(nbr_idx)]);
            let my_eff = placed_card.rank(dir) as i8 + element_mod;
            let nbr_eff = nbr_card.rank(dir.opposite()) as i8 + nbr_mod;
            if my_eff > nbr_eff {
                mark_capture(nbr_idx, dir.opposite(), CaptureCause::Basic, false);
            }
        }
    }

    // Commit Phase 1 flips (PS1 resolveCaptures).
    let mut initial_flips = Vec::with_capacity(capture_order.len());
    for &idx in &capture_order {
        let cell_ref = board[usize::from(idx)]
            .as_mut()
            .expect("captured cell must be occupied");
        cell_ref.owner = actor;
        initial_flips.push(FlipEvent {
            cell: idx,
            from_dir: captured_from_dir[usize::from(idx)],
            cause: captured[usize::from(idx)].expect("captured cause must be set"),
        });
    }

    // 4. Synchronous BFS Combo waves (triggered iff Same or Plus captured >= 1 enemy).
    let mut combo_waves: Vec<Vec<FlipEvent>> = Vec::new();
    if triggered_same || triggered_plus {
        // Finding 5 (T1): In PS1, ALL Phase 1 captures (including Basic) enter Wave 1.
        // In ModernStrict, only Same/Plus captures seed Combo.
        let mut frontier: Vec<CellIdx> = match profile {
            RuleProfile::Ps1Canonical => capture_order,
            RuleProfile::ModernStrict => capture_order
                .into_iter()
                .filter(|&idx| special_captured[usize::from(idx)])
                .collect(),
        };

        let mut wave: u8 = 1;
        while !frontier.is_empty() {
            let mut wave_flips: Vec<FlipEvent> = Vec::new();
            let mut scheduled = [false; 9];

            for &seed_idx in &frontier {
                let seed_cell =
                    board[usize::from(seed_idx)].expect("combo seed cell must be occupied");
                let seed_card = catalog.card(seed_cell.card_id);
                let seed_mod = element_modifier(
                    rules,
                    seed_card.element,
                    cell_elements[usize::from(seed_idx)],
                );

                for dir in Dir::ALL {
                    if let Some(nbr_idx) = dir.neighbor(seed_idx) {
                        let nbr_u = usize::from(nbr_idx);
                        if !scheduled[nbr_u]
                            && let Some(nbr) = board[nbr_u]
                            && nbr.owner != actor
                        {
                            let nbr_card = catalog.card(nbr.card_id);
                            let nbr_mod =
                                element_modifier(rules, nbr_card.element, cell_elements[nbr_u]);
                            let my_eff = seed_card.rank(dir) as i8 + seed_mod;
                            let nbr_eff = nbr_card.rank(dir.opposite()) as i8 + nbr_mod;
                            if my_eff > nbr_eff {
                                scheduled[nbr_u] = true;
                                wave_flips.push(FlipEvent {
                                    cell: nbr_idx,
                                    from_dir: dir.opposite().as_u8(),
                                    cause: CaptureCause::Combo { wave },
                                });
                            }
                        }
                    }
                }
            }

            if wave_flips.is_empty() {
                break;
            }

            for ev in &wave_flips {
                board[usize::from(ev.cell)]
                    .as_mut()
                    .expect("combo target cell must be occupied")
                    .owner = actor;
            }
            frontier = wave_flips.iter().map(|ev| ev.cell).collect();
            combo_waves.push(wave_flips);
            wave = wave.saturating_add(1);
        }
    }

    PlacementOutcome {
        element_mod,
        triggered_same,
        triggered_plus,
        same_wall_used,
        initial_flips,
        combo_waves,
    }
}

/// PS1 AI trade selection heuristic (`be_object3.c`): pick the highest `level` card(s),
/// breaking ties by lowest original slot index.
pub fn ai_choose_trade_slots(
    loser_initial_cards: &[CardId],
    count: usize,
    catalog: &CardCatalog,
) -> Vec<usize> {
    let take = count.min(loser_initial_cards.len());
    let mut indexed: Vec<(usize, u8)> = loser_initial_cards
        .iter()
        .enumerate()
        .map(|(slot, &cid)| (slot, catalog.card(cid).level))
        .collect();
    indexed.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    indexed
        .into_iter()
        .take(take)
        .map(|(slot, _)| slot)
        .collect()
}

/// Compute how many cards the winner claims under `TradeRule::Diff`.
///
/// Finding 7 (T1): `min(5, 2 * winner_score - 10)` -> 6-4: 2, 7-3: 4, 8-2 / 9-1: 5.
#[inline]
pub const fn diff_claim_count(winner_score: u8) -> usize {
    let doubled = (winner_score as usize) * 2;
    let raw = doubled.saturating_sub(10);
    if raw > 5 { 5 } else { raw }
}

/// Resolve post-match card trade settlement for a finished `MatchState`.
///
/// - `chosen_slots`: Optional manual slot selections (indices into the loser's initial hand)
///   for `One` / `Diff`. When `None`, uses PS1's `ai_choose_trade_slots` heuristic.
/// - Finding 7 (T1): `TradeRule::Direct` settles ownership transfers even on a 5-5 `Draw`.
pub fn resolve_trade(
    state: &MatchState,
    chosen_slots: Option<&[usize]>,
    catalog: &CardCatalog,
) -> Result<TradeSettlement, RuleError> {
    let outcome = match state.phase() {
        MatchPhase::Finished(outcome) => outcome,
        MatchPhase::InProgress | MatchPhase::SuddenDeathPending { .. } => {
            return Err(RuleError::MatchNotFinished);
        }
    };

    if state.no_claim() || state.is_agreed_draw() || state.trade_rule() == TradeRule::None {
        return Ok(TradeSettlement {
            rule: state.trade_rule(),
            no_claim: state.no_claim(),
            transfers: Vec::new(),
        });
    }

    match state.trade_rule() {
        TradeRule::None => Ok(TradeSettlement {
            rule: TradeRule::None,
            no_claim: false,
            transfers: Vec::new(),
        }),
        TradeRule::One => settle_pick_n(state, outcome, 1, chosen_slots, catalog),
        TradeRule::Diff => {
            let count = match outcome {
                MatchOutcome::Win(winner) => diff_claim_count(state.score(winner)),
                MatchOutcome::Draw => 0,
            };
            settle_pick_n(state, outcome, count, chosen_slots, catalog)
        }
        TradeRule::All => {
            let transfers = match outcome {
                MatchOutcome::Draw => Vec::new(),
                MatchOutcome::Win(winner) => {
                    let loser = winner.flip();
                    state
                        .initial_hand(loser)
                        .iter()
                        .map(|&card_id| TradeTransfer {
                            card_id,
                            from: loser,
                            to: winner,
                        })
                        .collect()
                }
            };
            Ok(TradeSettlement {
                rule: TradeRule::All,
                no_claim: false,
                transfers,
            })
        }
        TradeRule::Direct => {
            // Finding 7 (T1): Direct does NOT skip 5-5 draws!
            let mut transfers = Vec::new();
            for cell in state.board().iter().flatten() {
                if cell.owner != cell.initial_owner {
                    transfers.push(TradeTransfer {
                        card_id: cell.card_id,
                        from: cell.initial_owner,
                        to: cell.owner,
                    });
                }
            }
            for entry in state.hand(Owner::Player) {
                if entry.initial_owner != Owner::Player {
                    transfers.push(TradeTransfer {
                        card_id: entry.card_id,
                        from: entry.initial_owner,
                        to: Owner::Player,
                    });
                }
            }
            for entry in state.hand(Owner::Opponent) {
                if entry.initial_owner != Owner::Opponent {
                    transfers.push(TradeTransfer {
                        card_id: entry.card_id,
                        from: entry.initial_owner,
                        to: Owner::Opponent,
                    });
                }
            }
            Ok(TradeSettlement {
                rule: TradeRule::Direct,
                no_claim: false,
                transfers,
            })
        }
    }
}

fn settle_pick_n(
    state: &MatchState,
    outcome: MatchOutcome,
    requested_count: usize,
    chosen_slots: Option<&[usize]>,
    catalog: &CardCatalog,
) -> Result<TradeSettlement, RuleError> {
    let MatchOutcome::Win(winner) = outcome else {
        return Ok(TradeSettlement {
            rule: state.trade_rule(),
            no_claim: false,
            transfers: Vec::new(),
        });
    };

    let loser = winner.flip();
    let loser_cards = state.initial_hand(loser);
    let count = requested_count.min(loser_cards.len());
    if count == 0 {
        return Ok(TradeSettlement {
            rule: state.trade_rule(),
            no_claim: false,
            transfers: Vec::new(),
        });
    }

    let slots: Vec<usize> = match chosen_slots {
        Some(selected) => {
            if selected.len() != count {
                return Err(RuleError::InvalidTradeSelectionCount {
                    expected: count,
                    actual: selected.len(),
                });
            }
            let mut seen = Vec::with_capacity(count);
            for &slot in selected {
                if slot >= loser_cards.len() {
                    return Err(RuleError::TradeSlotOutOfRange {
                        slot,
                        max: loser_cards.len(),
                    });
                }
                if seen.contains(&slot) {
                    return Err(RuleError::DuplicateTradeSlot { slot });
                }
                seen.push(slot);
            }
            seen
        }
        None => ai_choose_trade_slots(loser_cards, count, catalog),
    };

    let transfers = slots
        .into_iter()
        .map(|slot| TradeTransfer {
            card_id: loser_cards[slot],
            from: loser,
            to: winner,
        })
        .collect();

    Ok(TradeSettlement {
        rule: state.trade_rule(),
        no_claim: false,
        transfers,
    })
}
