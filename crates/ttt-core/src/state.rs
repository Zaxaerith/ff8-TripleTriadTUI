// SPDX-License-Identifier: GPL-3.0-only
//! Match state machine, move actions, animation-ready `MoveResolution`, and outcomes (Contract 2).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bot_view::{BotView, OpponentPoolPrior};
use crate::cards::{CARD_COUNT, CardCatalog};
use crate::replay::{ReplayRecord, ReplayRound};
use crate::rng::Mulberry32;
use crate::rules::{TradeSettlement, generate_elements, resolve_placement};
use crate::types::{CardId, CellIdx, Dir, Element, Owner, RuleFlags, RuleProfile, TradeRule};

/// OQ-06: completed tied rounds required before a mutual draw is available.
pub const SUDDEN_DEATH_DRAW_OFFER_THRESHOLD: u8 = 5;

/// A card currently placed on the `3×3` board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BoardCell {
    pub card_id: CardId,
    pub owner: Owner,
    /// Original pre-match owner (preserved across Sudden Death rounds for `Direct` trade).
    pub initial_owner: Owner,
}

/// A card held in a player's hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HandEntry {
    pub card_id: CardId,
    /// Original pre-match owner (preserved across Sudden Death rounds).
    pub initial_owner: Owner,
    /// Whether this card was previously seen face-up by the opponent (e.g., carried
    /// over from the board into a Sudden Death round). Always `false` in round 0.
    pub revealed: bool,
}

/// A single move placing `hand_slot` onto board `cell` (`0..=8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MoveAction {
    /// Index into the acting player's current remaining hand (`0..hand.len()`).
    pub hand_slot: u8,
    /// Target board cell (`0..=8`).
    pub cell: CellIdx,
}

/// Cause of a card flip (Contract 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaptureCause {
    Basic,
    Same,
    Plus,
    /// Synchronous BFS Combo wave (`wave = 1, 2, ...`).
    Combo {
        wave: u8,
    },
}

/// Visual banner rule priority matching PS1 (`Same` takes precedence over `Plus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpecialBanner {
    Same,
    Plus,
}

/// Single directional card flip event (Contract 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FlipEvent {
    pub cell: CellIdx,
    /// Direction (`Dir as u8`: 0=Up, 1=Down, 2=Left, 3=Right) from the flipped card
    /// toward the attacking card (the side the flip came from), for TUI flip axis selection.
    pub from_dir: u8,
    pub cause: CaptureCause,
}

impl FlipEvent {
    #[inline]
    pub const fn from_direction(self) -> Option<Dir> {
        Dir::from_u8(self.from_dir)
    }

    #[inline]
    pub const fn is_horizontal(self) -> bool {
        matches!(self.from_direction(), Some(Dir::Left | Dir::Right))
    }
}

/// Final outcome of an entire Triple Triad match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MatchOutcome {
    Win(Owner),
    Draw,
}

impl MatchOutcome {
    #[inline]
    pub const fn winner(self) -> Option<Owner> {
        match self {
            Self::Win(owner) => Some(owner),
            Self::Draw => None,
        }
    }
}

/// Outcome at the end of a single 9-ply round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RoundOutcome {
    Win(Owner),
    Draw,
    SuddenDeathTriggered { next_round: u8 },
}

impl RoundOutcome {
    #[inline]
    pub const fn winner(self) -> Option<Owner> {
        match self {
            Self::Win(owner) => Some(owner),
            Self::Draw | Self::SuddenDeathTriggered { .. } => None,
        }
    }
}

/// Current lifecycle phase of a `MatchState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MatchPhase {
    InProgress,
    SuddenDeathPending { next_round: u8 },
    Finished(MatchOutcome),
}

/// Complete animation-ready result of applying one move (Contract 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveResolution {
    pub actor: Owner,
    pub card_id: CardId,
    pub cell: CellIdx,
    pub element_mod: i8,
    pub triggered_same: bool,
    pub triggered_plus: bool,
    pub same_wall_used: bool,
    pub initial_flips: Vec<FlipEvent>,
    pub combo_waves: Vec<Vec<FlipEvent>>,
    pub score_player: u8,
    pub score_opponent: u8,
    pub round_outcome: Option<RoundOutcome>,
}

impl MoveResolution {
    /// Visual banner precedence matching PS1 `be_object1b.c`: `Same` overrides `Plus`.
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

    /// Total number of opponent cards flipped (initial + all combo waves).
    pub fn total_flips(&self) -> usize {
        self.initial_flips.len() + self.combo_waves.iter().map(Vec::len).sum::<usize>()
    }
}

/// Errors returned by `MatchState` construction and transitions.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MatchError {
    #[error("card id {0} is out of valid range 0..110")]
    InvalidCardId(CardId),
    #[error("move rejected: match is not accepting moves in phase {0:?}")]
    MatchNotInProgress(MatchPhase),
    #[error("hand slot {slot} is out of range for hand length {hand_len}")]
    InvalidHandSlot { slot: u8, hand_len: usize },
    #[error("board cell {0} is out of range 0..9")]
    InvalidCell(CellIdx),
    #[error("board cell {0} is already occupied")]
    CellOccupied(CellIdx),
    #[error("cannot advance sudden death when phase is {0:?}")]
    SuddenDeathNotPending(MatchPhase),
    #[error("draw agreement requires an unfinished Sudden Death match at round 5 or later")]
    DrawAgreementUnavailable,
}

/// Configuration for starting a new `MatchState`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchConfig {
    pub seed: u32,
    pub rules: RuleFlags,
    pub profile: RuleProfile,
    pub trade_rule: TradeRule,
    /// PS1 bit 29 (`NoClaim`): disables post-match card transfers when `true`.
    pub no_claim: bool,
    /// Explicit starting side, or `None` to flip a deterministic 50/50 coin from `seed`.
    pub first_turn: Option<Owner>,
    /// Optional deterministic cap on Sudden Death rounds (`None` = PS1 canonical unlimited).
    pub max_sudden_death_rounds: Option<u8>,
    /// Optional custom initial board elements (overrides RNG roll on Round 0).
    pub custom_initial_elements: Option<[Element; 9]>,
    /// Optional publicly known pool prior for Opponent (Player's `BotView`).
    pub opponent_pool_prior: Option<OpponentPoolPrior>,
    /// Optional publicly known pool prior for Player (Opponent's `BotView`).
    pub player_pool_prior: Option<OpponentPoolPrior>,
}

impl Default for MatchConfig {
    fn default() -> Self {
        Self {
            seed: 1,
            rules: RuleFlags::empty(),
            profile: RuleProfile::Ps1Canonical,
            trade_rule: TradeRule::One,
            no_claim: false,
            first_turn: None,
            max_sudden_death_rounds: None,
            custom_initial_elements: None,
            opponent_pool_prior: None,
            player_pool_prior: None,
        }
    }
}

/// Full authoritative Triple Triad match state.
///
/// **Security / Isolation Note**: Never pass `MatchState` directly to AI solvers or
/// external TTI engines; always project via [`MatchState::to_bot_view`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchState {
    seed: u32,
    rng: Mulberry32,
    rules: RuleFlags,
    profile: RuleProfile,
    trade_rule: TradeRule,
    no_claim: bool,
    max_sudden_death_rounds: Option<u8>,
    initial_elements_override: Option<[Element; 9]>,

    initial_first_turn: Owner,
    initial_player_hand: Vec<CardId>,
    initial_opponent_hand: Vec<CardId>,

    first_turn: Owner,
    turn: Owner,
    ply: u8,
    sudden_death_round: u8,
    phase: MatchPhase,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    agreed_draw: bool,

    board: [Option<BoardCell>; 9],
    cell_elements: [Element; 9],
    player_hand: Vec<HandEntry>,
    opponent_hand: Vec<HandEntry>,

    opponent_pool_prior: Option<OpponentPoolPrior>,
    player_pool_prior: Option<OpponentPoolPrior>,

    // Deterministic history for replay export.
    completed_rounds: Vec<ReplayRound>,
    current_round_start_player_hand: Vec<CardId>,
    current_round_start_opponent_hand: Vec<CardId>,
    current_round_moves: Vec<MoveAction>,
}

impl MatchState {
    /// Start a new 5v5 match from `config` and initial hands.
    pub fn new(
        config: MatchConfig,
        player_hand: [CardId; 5],
        opponent_hand: [CardId; 5],
    ) -> Result<Self, MatchError> {
        for &cid in player_hand.iter().chain(opponent_hand.iter()) {
            if usize::from(cid) >= CARD_COUNT {
                return Err(MatchError::InvalidCardId(cid));
            }
        }

        let mut rng = Mulberry32::new(config.seed);
        // Always advance the coin-toss RNG draw so `first_turn: None` and
        // `first_turn: Some(resolved)` (e.g. during ReplayRecord::verify) share
        // the exact same RNG stream for Elemental generation & Sudden Death.
        let coin_first = if rng.next_bool() {
            Owner::Player
        } else {
            Owner::Opponent
        };
        let first_turn = config.first_turn.unwrap_or(coin_first);

        let cell_elements = match config.custom_initial_elements {
            Some(elems) => {
                if config.rules.has(RuleFlags::ELEMENTAL) {
                    elems
                } else {
                    [Element::None; 9]
                }
            }
            None => generate_elements(config.rules, &mut rng),
        };

        let p_entries: Vec<HandEntry> = player_hand
            .iter()
            .map(|&card_id| HandEntry {
                card_id,
                initial_owner: Owner::Player,
                revealed: false,
            })
            .collect();
        let o_entries: Vec<HandEntry> = opponent_hand
            .iter()
            .map(|&card_id| HandEntry {
                card_id,
                initial_owner: Owner::Opponent,
                revealed: false,
            })
            .collect();

        Ok(Self {
            seed: config.seed,
            rng,
            rules: config.rules,
            profile: config.profile,
            trade_rule: config.trade_rule,
            no_claim: config.no_claim,
            max_sudden_death_rounds: config.max_sudden_death_rounds,
            initial_elements_override: config.custom_initial_elements,
            initial_first_turn: first_turn,
            initial_player_hand: player_hand.to_vec(),
            initial_opponent_hand: opponent_hand.to_vec(),
            first_turn,
            turn: first_turn,
            ply: 0,
            sudden_death_round: 0,
            phase: MatchPhase::InProgress,
            agreed_draw: false,
            board: [None; 9],
            cell_elements,
            player_hand: p_entries,
            opponent_hand: o_entries,
            opponent_pool_prior: config.opponent_pool_prior,
            player_pool_prior: config.player_pool_prior,
            completed_rounds: Vec::new(),
            current_round_start_player_hand: player_hand.to_vec(),
            current_round_start_opponent_hand: opponent_hand.to_vec(),
            current_round_moves: Vec::with_capacity(9),
        })
    }

    /// Construct a `MatchState` directly from a parsed position (used by `TTPos::into_match_state`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_raw_position(
        seed: u32,
        rules: RuleFlags,
        profile: RuleProfile,
        trade_rule: TradeRule,
        sudden_death_round: u8,
        first_turn: Owner,
        turn: Owner,
        board: [Option<BoardCell>; 9],
        cell_elements: [Element; 9],
        player_hand: Vec<HandEntry>,
        opponent_hand: Vec<HandEntry>,
    ) -> Self {
        let ply = board.iter().filter(|c| c.is_some()).count() as u8;
        let mut initial_player_hand = Vec::with_capacity(5);
        let mut initial_opponent_hand = Vec::with_capacity(5);
        for cell in board.iter().flatten() {
            match cell.initial_owner {
                Owner::Player => initial_player_hand.push(cell.card_id),
                Owner::Opponent => initial_opponent_hand.push(cell.card_id),
            }
        }
        for entry in player_hand.iter().chain(opponent_hand.iter()) {
            match entry.initial_owner {
                Owner::Player => initial_player_hand.push(entry.card_id),
                Owner::Opponent => initial_opponent_hand.push(entry.card_id),
            }
        }

        let phase = if ply >= 9 {
            let sp = Self::count_score(&board, &player_hand, Owner::Player);
            let so = Self::count_score(&board, &opponent_hand, Owner::Opponent);
            if sp > so {
                MatchPhase::Finished(MatchOutcome::Win(Owner::Player))
            } else if so > sp {
                MatchPhase::Finished(MatchOutcome::Win(Owner::Opponent))
            } else if rules.has(RuleFlags::SUDDEN_DEATH) {
                MatchPhase::SuddenDeathPending {
                    next_round: sudden_death_round.saturating_add(1),
                }
            } else {
                MatchPhase::Finished(MatchOutcome::Draw)
            }
        } else {
            MatchPhase::InProgress
        };

        let cur_p: Vec<CardId> = player_hand.iter().map(|e| e.card_id).collect();
        let cur_o: Vec<CardId> = opponent_hand.iter().map(|e| e.card_id).collect();

        Self {
            seed,
            rng: Mulberry32::new(seed),
            rules,
            profile,
            trade_rule,
            no_claim: false,
            max_sudden_death_rounds: None,
            initial_elements_override: Some(cell_elements),
            initial_first_turn: first_turn,
            initial_player_hand,
            initial_opponent_hand,
            first_turn,
            turn,
            ply,
            sudden_death_round,
            phase,
            agreed_draw: false,
            board,
            cell_elements,
            player_hand,
            opponent_hand,
            opponent_pool_prior: None,
            player_pool_prior: None,
            completed_rounds: Vec::new(),
            current_round_start_player_hand: cur_p,
            current_round_start_opponent_hand: cur_o,
            current_round_moves: Vec::new(),
        }
    }

    #[inline]
    fn count_score(board: &[Option<BoardCell>; 9], hand: &[HandEntry], side: Owner) -> u8 {
        let on_board = board
            .iter()
            .filter(|c| matches!(c, Some(bc) if bc.owner == side))
            .count();
        (on_board + hand.len()) as u8
    }

    // --- Accessors ---

    #[inline]
    pub const fn seed(&self) -> u32 {
        self.seed
    }

    #[inline]
    pub const fn rules(&self) -> RuleFlags {
        self.rules
    }

    #[inline]
    pub const fn profile(&self) -> RuleProfile {
        self.profile
    }

    #[inline]
    pub const fn trade_rule(&self) -> TradeRule {
        self.trade_rule
    }

    #[inline]
    pub const fn no_claim(&self) -> bool {
        self.no_claim
    }

    #[inline]
    pub const fn first_turn(&self) -> Owner {
        self.first_turn
    }

    #[inline]
    pub const fn turn(&self) -> Owner {
        self.turn
    }

    #[inline]
    pub const fn ply(&self) -> u8 {
        self.ply
    }

    #[inline]
    pub const fn sudden_death_round(&self) -> u8 {
        self.sudden_death_round
    }

    #[inline]
    pub const fn phase(&self) -> MatchPhase {
        self.phase
    }

    #[inline]
    pub const fn match_outcome(&self) -> Option<MatchOutcome> {
        match self.phase {
            MatchPhase::Finished(outcome) => Some(outcome),
            MatchPhase::InProgress | MatchPhase::SuddenDeathPending { .. } => None,
        }
    }

    /// Whether both sides may agree to end an unfinished Sudden Death match in a draw.
    pub const fn can_agree_draw(&self) -> bool {
        self.rules.has(RuleFlags::SUDDEN_DEATH)
            && self.sudden_death_round >= SUDDEN_DEATH_DRAW_OFFER_THRESHOLD
            && !matches!(self.phase, MatchPhase::Finished(_))
    }

    /// Whether the match ended by mutual agreement.
    pub const fn is_agreed_draw(&self) -> bool {
        self.agreed_draw
    }

    /// End the match by mutual agreement, with a 5-5 settlement and no card transfers.
    /// The actual board, remaining hands and played moves are retained for review.
    pub fn agree_draw(&mut self) -> Result<MatchOutcome, MatchError> {
        if !self.can_agree_draw() {
            return Err(MatchError::DrawAgreementUnavailable);
        }

        if matches!(self.phase, MatchPhase::SuddenDeathPending { .. }) {
            // The final full round has already been recorded by apply_move.
            // A standalone TTPos may have no preceding move history.
            if let Some(round) = self.completed_rounds.last_mut() {
                round.outcome = RoundOutcome::Draw;
            }
        } else {
            self.completed_rounds.push(ReplayRound {
                sudden_death_round: self.sudden_death_round,
                first_turn: self.first_turn,
                cell_elements: self.cell_elements,
                player_hand: self.current_round_start_player_hand.clone(),
                opponent_hand: self.current_round_start_opponent_hand.clone(),
                moves: self.current_round_moves.clone(),
                score_player: 5,
                score_opponent: 5,
                outcome: RoundOutcome::Draw,
            });
        }

        self.agreed_draw = true;
        self.phase = MatchPhase::Finished(MatchOutcome::Draw);
        Ok(MatchOutcome::Draw)
    }

    #[inline]
    pub const fn board(&self) -> &[Option<BoardCell>; 9] {
        &self.board
    }

    #[inline]
    pub const fn cell_elements(&self) -> &[Element; 9] {
        &self.cell_elements
    }

    #[inline]
    pub fn hand(&self, side: Owner) -> &[HandEntry] {
        match side {
            Owner::Player => &self.player_hand,
            Owner::Opponent => &self.opponent_hand,
        }
    }

    /// Original starting hand of `side` from Round 0 (used for `One`/`Diff`/`All` trade rules).
    #[inline]
    pub fn initial_hand(&self, side: Owner) -> &[CardId] {
        match side {
            Owner::Player => &self.initial_player_hand,
            Owner::Opponent => &self.initial_opponent_hand,
        }
    }

    /// Current score of `side` (`board cards owned + unplayed cards in hand`),
    /// or the agreed 5-5 settlement score after a mutual draw.
    #[inline]
    pub fn score(&self, side: Owner) -> u8 {
        if self.agreed_draw {
            5
        } else {
            Self::count_score(&self.board, self.hand(side), side)
        }
    }

    /// Return all legal `(hand_slot, cell)` moves for the side to move.
    pub fn legal_moves(&self) -> Vec<MoveAction> {
        if !matches!(self.phase, MatchPhase::InProgress) {
            return Vec::new();
        }
        let hand_len = self.hand(self.turn).len();
        let mut moves = Vec::with_capacity(hand_len * (9 - usize::from(self.ply)));
        for slot in 0..hand_len {
            for cell in 0..9u8 {
                if self.board[usize::from(cell)].is_none() {
                    moves.push(MoveAction {
                        hand_slot: slot as u8,
                        cell,
                    });
                }
            }
        }
        moves
    }

    /// Apply a single move by `self.turn` and return its structured `MoveResolution`.
    pub fn apply_move(
        &mut self,
        action: MoveAction,
        catalog: &CardCatalog,
    ) -> Result<MoveResolution, MatchError> {
        if !matches!(self.phase, MatchPhase::InProgress) {
            return Err(MatchError::MatchNotInProgress(self.phase));
        }
        if action.cell >= 9 {
            return Err(MatchError::InvalidCell(action.cell));
        }
        if self.board[usize::from(action.cell)].is_some() {
            return Err(MatchError::CellOccupied(action.cell));
        }

        let actor = self.turn;
        let hand_len = self.hand(actor).len();
        if usize::from(action.hand_slot) >= hand_len {
            return Err(MatchError::InvalidHandSlot {
                slot: action.hand_slot,
                hand_len,
            });
        }

        let entry = match actor {
            Owner::Player => self.player_hand.remove(usize::from(action.hand_slot)),
            Owner::Opponent => self.opponent_hand.remove(usize::from(action.hand_slot)),
        };

        let placement = resolve_placement(
            &mut self.board,
            &self.cell_elements,
            self.rules,
            self.profile,
            actor,
            entry.initial_owner,
            entry.card_id,
            action.cell,
            catalog,
        );

        self.ply += 1;
        self.turn = actor.flip();
        self.current_round_moves.push(action);

        let score_player = self.score(Owner::Player);
        let score_opponent = self.score(Owner::Opponent);

        let round_outcome = if self.ply >= 9 {
            let outcome = if score_player > score_opponent {
                self.phase = MatchPhase::Finished(MatchOutcome::Win(Owner::Player));
                RoundOutcome::Win(Owner::Player)
            } else if score_opponent > score_player {
                self.phase = MatchPhase::Finished(MatchOutcome::Win(Owner::Opponent));
                RoundOutcome::Win(Owner::Opponent)
            } else if self.rules.has(RuleFlags::SUDDEN_DEATH)
                && self
                    .max_sudden_death_rounds
                    .is_none_or(|cap| self.sudden_death_round < cap)
            {
                let next_round = self.sudden_death_round.saturating_add(1);
                self.phase = MatchPhase::SuddenDeathPending { next_round };
                RoundOutcome::SuddenDeathTriggered { next_round }
            } else {
                self.phase = MatchPhase::Finished(MatchOutcome::Draw);
                RoundOutcome::Draw
            };

            self.completed_rounds.push(ReplayRound {
                sudden_death_round: self.sudden_death_round,
                first_turn: self.first_turn,
                cell_elements: self.cell_elements,
                player_hand: self.current_round_start_player_hand.clone(),
                opponent_hand: self.current_round_start_opponent_hand.clone(),
                moves: self.current_round_moves.clone(),
                score_player,
                score_opponent,
                outcome,
            });

            Some(outcome)
        } else {
            None
        };

        Ok(MoveResolution {
            actor,
            card_id: entry.card_id,
            cell: action.cell,
            element_mod: placement.element_mod,
            triggered_same: placement.triggered_same,
            triggered_plus: placement.triggered_plus,
            same_wall_used: placement.same_wall_used,
            initial_flips: placement.initial_flips,
            combo_waves: placement.combo_waves,
            score_player,
            score_opponent,
            round_outcome,
        })
    }

    /// Transition from `MatchPhase::SuddenDeathPending` into the next Sudden Death round.
    ///
    /// Finding 6 (T1):
    /// 1. Rebuilds both 5-card hands according to the current ownership of all 10 cards
    ///    (9 board cards + 1 unplayed hand card), preserving each card's `initial_owner`
    ///    for `Direct` trade settlement and marking board-carried cards as `revealed`.
    /// 2. Re-rolls all 9 Elemental cells via deterministic RNG.
    /// 3. Strictly flips `first_turn` (no coin re-toss: prior second player goes first).
    pub fn advance_sudden_death(&mut self) -> Result<(), MatchError> {
        let next_round = match self.phase {
            MatchPhase::SuddenDeathPending { next_round } => next_round,
            other => return Err(MatchError::SuddenDeathNotPending(other)),
        };

        let mut next_player_hand = Vec::with_capacity(5);
        let mut next_opponent_hand = Vec::with_capacity(5);

        // Cards from the board were seen face-up by both sides -> revealed = true.
        for cell in self.board.iter().flatten() {
            let entry = HandEntry {
                card_id: cell.card_id,
                initial_owner: cell.initial_owner,
                revealed: true,
            };
            match cell.owner {
                Owner::Player => next_player_hand.push(entry),
                Owner::Opponent => next_opponent_hand.push(entry),
            }
        }

        // Remaining unplayed card(s) keep their existing `revealed` visibility!
        for entry in self.player_hand.drain(..) {
            next_player_hand.push(entry);
        }
        for entry in self.opponent_hand.drain(..) {
            next_opponent_hand.push(entry);
        }

        debug_assert_eq!(next_player_hand.len(), 5);
        debug_assert_eq!(next_opponent_hand.len(), 5);

        self.board = [None; 9];
        self.cell_elements = generate_elements(self.rules, &mut self.rng);
        self.player_hand = next_player_hand;
        self.opponent_hand = next_opponent_hand;
        self.ply = 0;
        self.sudden_death_round = next_round;
        // Finding 6 (T1): Force first-turn inversion without re-flipping coin.
        self.first_turn = self.first_turn.flip();
        self.turn = self.first_turn;
        self.phase = MatchPhase::InProgress;

        self.current_round_start_player_hand = self.player_hand.iter().map(|e| e.card_id).collect();
        self.current_round_start_opponent_hand =
            self.opponent_hand.iter().map(|e| e.card_id).collect();
        self.current_round_moves.clear();

        Ok(())
    }

    /// Project this authoritative state into a strictly information-isolated [`BotView`] (Contract 3).
    ///
    /// - When `!rules.has(OPEN)` and `sudden_death_round == 0`, `opp_known_cards` is ALL `None`.
    /// - Never leaks hidden opponent card IDs, hidden `initial_owner`, or internal RNG state.
    /// - After a mutual draw, the view retains the actual last position. Match lifecycle and
    ///   the agreed settlement score are available through `phase()` and `score()` on `MatchState`.
    pub fn to_bot_view(&self, side: Owner) -> BotView {
        let my_hand = self.hand(side).iter().map(|e| e.card_id).collect();
        let opp_hand = self.hand(side.flip());
        let is_open = self.rules.has(RuleFlags::OPEN);

        let opp_known_cards = opp_hand
            .iter()
            .map(|e| {
                if is_open || e.revealed {
                    Some(e.card_id)
                } else {
                    None
                }
            })
            .collect();

        let opp_pool_prior = match side {
            Owner::Player => self.opponent_pool_prior.clone(),
            Owner::Opponent => self.player_pool_prior.clone(),
        };

        BotView {
            side,
            turn: self.turn,
            ply: self.ply,
            sudden_death_round: self.sudden_death_round,
            rules: self.rules,
            profile: self.profile,
            trade_rule: self.trade_rule,
            board: self.board,
            cell_elements: self.cell_elements,
            my_hand,
            opp_hand_count: opp_hand.len() as u8,
            opp_known_cards,
            opp_pool_prior,
        }
    }

    /// Export a complete deterministic [`ReplayRecord`] for all completed rounds so far.
    pub fn export_replay(&self, trade_settlement: Option<TradeSettlement>) -> ReplayRecord {
        let mut init_p = [0u8; 5];
        let mut init_o = [0u8; 5];
        for (dst, &src) in init_p.iter_mut().zip(self.initial_player_hand.iter()) {
            *dst = src;
        }
        for (dst, &src) in init_o.iter_mut().zip(self.initial_opponent_hand.iter()) {
            *dst = src;
        }

        ReplayRecord {
            schema_version: 1,
            seed: self.seed,
            rules: self.rules,
            profile: self.profile,
            trade_rule: self.trade_rule,
            no_claim: self.no_claim,
            max_sudden_death_rounds: self.max_sudden_death_rounds,
            initial_elements_override: self.initial_elements_override,
            initial_first_turn: self.initial_first_turn,
            initial_player_hand: init_p,
            initial_opponent_hand: init_o,
            rounds: self.completed_rounds.clone(),
            final_outcome: self.match_outcome(),
            trade_settlement,
        }
    }
}
