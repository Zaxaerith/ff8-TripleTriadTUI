// SPDX-License-Identifier: GPL-3.0-only
//! Compact stack-allocated `FastState` search kernel with incremental Zobrist
//! hashing, duplicate-card pruning, and 100% PS1 / ModernStrict rule fidelity.

use std::sync::OnceLock;

use ttt_core::{
    BotView, CARD_COUNT, CardCatalog, CardId, Dir, Element, MoveAction, Mulberry32, Owner,
    RuleFlags, RuleProfile, TradeRule,
};

pub const EMPTY_CELL: u8 = 0xFF;
pub const PROFILE_PS1: u8 = 0;
pub const PROFILE_MODERN: u8 = 1;

/// Precomputed neighbor lookup table `NEIGHBORS[cell][dir]` (`0xFF` = wall).
/// Direction indices match `ttt_core::Dir`: `0=Up, 1=Down, 2=Left, 3=Right` (`dir ^ 1` is opposite).
pub const NEIGHBORS: [[u8; 4]; 9] = [
    [EMPTY_CELL, 3, EMPTY_CELL, 1], // 0: NW
    [EMPTY_CELL, 4, 0, 2],          // 1: N
    [EMPTY_CELL, 5, 1, EMPTY_CELL], // 2: NE
    [0, 6, EMPTY_CELL, 4],          // 3: W
    [1, 7, 3, 5],                   // 4: Center
    [2, 8, 4, EMPTY_CELL],          // 5: E
    [3, EMPTY_CELL, EMPTY_CELL, 7], // 6: SW
    [4, EMPTY_CELL, 6, 8],          // 7: S
    [5, EMPTY_CELL, 7, EMPTY_CELL], // 8: SE
];

/// Compact packed move inside search (`(slot_bit << 4) | cell`).
/// `slot_bit` is the bit index `0..5` in `FastState::hand_mask[turn]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FastMove(pub u8);

impl FastMove {
    pub const NONE: Self = Self(0xFF);

    #[inline]
    pub const fn new(slot_bit: u8, cell: u8) -> Self {
        Self((slot_bit << 4) | (cell & 0x0F))
    }

    #[inline]
    pub const fn is_none(self) -> bool {
        self.0 == 0xFF
    }

    #[inline]
    pub const fn slot_bit(self) -> u8 {
        self.0 >> 4
    }

    #[inline]
    pub const fn cell(self) -> u8 {
        self.0 & 0x0F
    }

    /// Convert internal `slot_bit` into `ttt_core::MoveAction` (compact index into remaining hand).
    #[inline]
    pub const fn to_move_action(self, hand_mask: u8) -> MoveAction {
        let bit = self.slot_bit();
        let lower_mask = (1u8 << bit).wrapping_sub(1);
        let compact_slot = (hand_mask & lower_mask).count_ones() as u8;
        MoveAction {
            hand_slot: compact_slot,
            cell: self.cell(),
        }
    }

    /// Convert compact `ttt_core::MoveAction` into internal `FastMove` for a given `hand_mask`.
    #[inline]
    pub fn from_move_action(action: MoveAction, hand_mask: u8) -> Option<Self> {
        if action.cell >= 9 {
            return None;
        }
        let mut seen = 0u8;
        let mut mask = hand_mask;
        while mask != 0 {
            let bit = mask.trailing_zeros() as u8;
            if seen == action.hand_slot {
                return Some(Self::new(bit, action.cell));
            }
            seen += 1;
            mask &= mask - 1;
        }
        None
    }
}

/// Flattened, cache-friendly card stat table built once per search from `&CardCatalog`.
#[derive(Debug, Clone)]
pub struct FastCatalog {
    /// `ranks[card_id][dir]` in `1..=10` (`0=Up, 1=Down, 2=Left, 3=Right`).
    pub ranks: [[u8; 4]; CARD_COUNT],
    /// `elem[card_id]` matching `Element as u8` (`0=None, 1..=8`).
    pub elem: [u8; CARD_COUNT],
    /// `level[card_id]` in `1..=10`.
    pub level: [u8; CARD_COUNT],
    /// Whether `card_id` is a world-unique Lv8–10 rare card (`id >= 77` or `is_rare_singleton`).
    pub is_rare: [bool; CARD_COUNT],
    /// Whether `card_id` is excluded from standard NPC level-tier dealing (e.g. PuPu #47).
    pub excluded_from_npc_tier: [bool; CARD_COUNT],
    /// Sum of the four card ranks (`4..=40`).
    pub power: [u8; CARD_COUNT],
}

impl FastCatalog {
    pub fn from_catalog(catalog: &CardCatalog) -> Self {
        let mut ranks = [[1u8; 4]; CARD_COUNT];
        let mut elem = [0u8; CARD_COUNT];
        let mut level = [1u8; CARD_COUNT];
        let mut is_rare = [false; CARD_COUNT];
        let mut excluded_from_npc_tier = [false; CARD_COUNT];
        let mut power = [4u8; CARD_COUNT];

        for card in catalog.cards() {
            let id = usize::from(card.id);
            if id < CARD_COUNT {
                let u = card.rank(Dir::Up);
                let d = card.rank(Dir::Down);
                let l = card.rank(Dir::Left);
                let r = card.rank(Dir::Right);
                ranks[id] = [u, d, l, r];
                elem[id] = card.element as u8;
                level[id] = card.level;
                is_rare[id] = card.is_rare_singleton;
                excluded_from_npc_tier[id] = card.excluded_from_npc_tier;
                power[id] = u + d + l + r;
            }
        }

        Self {
            ranks,
            elem,
            level,
            is_rare,
            excluded_from_npc_tier,
            power,
        }
    }
}

/// Deterministic Zobrist hash tables shared across all searches.
pub struct ZobristTables {
    /// `cell[pos][card_id][owner]`
    pub cell: [[[u64; 2]; CARD_COUNT]; 9],
    /// `hand_copy[side][card_id][count]` where `count == 0` is always `0`.
    /// Encodes remaining hand multisets cleanly even with duplicate cards.
    pub hand_copy: [[[u64; 6]; CARD_COUNT]; 2],
    /// XORed when `turn == 1` (`Owner::Player`).
    pub turn: u64,
}

static ZOBRIST: OnceLock<ZobristTables> = OnceLock::new();

#[inline]
pub fn zobrist_tables() -> &'static ZobristTables {
    ZOBRIST.get_or_init(|| {
        let mut rng = Mulberry32::new(0x0FF8_77A1);
        let mut cell = [[[0u64; 2]; CARD_COUNT]; 9];
        for pos in &mut cell {
            for card in pos.iter_mut() {
                card[0] = rng.next_u64();
                card[1] = rng.next_u64();
            }
        }

        let mut hand_copy = [[[0u64; 6]; CARD_COUNT]; 2];
        for side in &mut hand_copy {
            for card in side.iter_mut() {
                card[0] = 0;
                for slot in card.iter_mut().skip(1) {
                    *slot = rng.next_u64();
                }
            }
        }

        let turn = rng.next_u64();
        ZobristTables {
            cell,
            hand_copy,
            turn,
        }
    })
}

/// Compact summary returned by `FastState::apply_move`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FastMoveSummary {
    pub total_flips: u8,
    pub triggered_same: bool,
    pub triggered_plus: bool,
}

/// Stack-allocated `Copy` board state (<= 64 bytes) for high-speed tree search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FastState {
    pub zobrist: u64,
    /// Bit `i` is `1` when occupied cell `i` is currently owned by `Owner::Player` (1), `0` for `Opponent` (0).
    pub cells_owner_mask: u16,
    /// Bit `i` is `1` when cell `i` is occupied (`0..9`).
    pub cells_occ_mask: u16,
    /// Bit `i` is `1` when occupied cell `i` originally belonged to `Owner::Player`.
    pub cells_init_mask: u16,
    /// 5-bit mask per side (`0=Opponent, 1=Player`) of unused hand slots.
    pub hand_mask: [u8; 2],
    /// Card ID (`0..=109`) on each board cell, or `0xFF` if empty.
    pub cells_card: [u8; 9],
    /// Element (`Element as u8`: `0=None, 1..=8`) on each board cell.
    pub cell_elem: [u8; 9],
    /// Card IDs in each side's hand slots (`0..5`).
    pub hands: [[u8; 5]; 2],
    /// Bit `s` is `1` when slot `s` originally belonged to `Owner::Player`.
    pub hand_init_mask: [u8; 2],
    /// Side to move (`0 = Opponent, 1 = Player`).
    pub turn: u8,
    /// Number of cards already placed in this round (`0..=9`).
    pub ply: u8,
    /// `RuleFlags.0` bitmask.
    pub rules: u8,
    /// `0 = Ps1Canonical, 1 = ModernStrict`.
    pub profile: u8,
    /// `TradeRule as u8`.
    pub trade_rule: u8,
    /// Current Sudden Death round (`0` = initial round).
    pub sd_round: u8,
}

#[inline]
pub const fn fast_elem_mod(rules: u8, card_elem: u8, cell_elem: u8) -> i8 {
    if (rules & RuleFlags::ELEMENTAL) == 0 || cell_elem == 0 {
        0
    } else if card_elem == cell_elem {
        1
    } else {
        -1
    }
}

#[inline]
pub const fn profile_to_u8(profile: RuleProfile) -> u8 {
    match profile {
        RuleProfile::Ps1Canonical => PROFILE_PS1,
        RuleProfile::ModernStrict => PROFILE_MODERN,
    }
}

impl FastState {
    /// Construct a `FastState` from a `BotView` and a fully instantiated opponent hand slice
    /// (either the known hand in Open mode, or a sampled determinization in Closed mode).
    pub fn from_bot_view_with_opp_hand(view: &BotView, opp_hand: &[CardId]) -> Self {
        let mut cells_card = [EMPTY_CELL; 9];
        let mut cells_owner_mask = 0u16;
        let mut cells_occ_mask = 0u16;
        let mut cells_init_mask = 0u16;
        let mut cell_elem = [0u8; 9];

        for i in 0..9 {
            cell_elem[i] = view.cell_elements[i] as u8;
            if let Some(bc) = view.board[i] {
                cells_card[i] = bc.card_id;
                cells_occ_mask |= 1u16 << i;
                if bc.owner == Owner::Player {
                    cells_owner_mask |= 1u16 << i;
                }
                if bc.initial_owner == Owner::Player {
                    cells_init_mask |= 1u16 << i;
                }
            }
        }

        let mut hands = [[EMPTY_CELL; 5]; 2];
        let mut hand_mask = [0u8; 2];
        let mut hand_init_mask = [0u8; 2];

        let my_idx = view.side.index();
        let opp_idx = view.side.flip().index();

        for (slot, &cid) in view.my_hand.iter().take(5).enumerate() {
            hands[my_idx][slot] = cid;
            hand_mask[my_idx] |= 1u8 << slot;
            if my_idx == 1 {
                hand_init_mask[my_idx] |= 1u8 << slot;
            }
        }

        let opp_len = opp_hand.len().min(usize::from(view.opp_hand_count)).min(5);
        for (slot, &cid) in opp_hand.iter().take(opp_len).enumerate() {
            hands[opp_idx][slot] = cid;
            hand_mask[opp_idx] |= 1u8 << slot;
            if opp_idx == 1 {
                hand_init_mask[opp_idx] |= 1u8 << slot;
            }
        }

        let mut st = Self {
            zobrist: 0,
            cells_owner_mask,
            cells_occ_mask,
            cells_init_mask,
            hand_mask,
            cells_card,
            cell_elem,
            hands,
            hand_init_mask,
            turn: view.turn as u8,
            ply: view.ply,
            rules: view.rules.0,
            profile: profile_to_u8(view.profile),
            trade_rule: view.trade_rule as u8,
            sd_round: view.sudden_death_round,
        };
        st.zobrist = st.compute_zobrist();
        st
    }

    /// Construct a `FastState` directly from a perfect-information `BotView`.
    /// Returns `None` if any opponent card is still hidden.
    pub fn from_perfect_bot_view(view: &BotView) -> Option<Self> {
        if !view.is_perfect_information() {
            return None;
        }
        let mut opp_hand = [0u8; 5];
        let count = usize::from(view.opp_hand_count).min(5);
        for (i, opt) in view.opp_known_cards.iter().take(count).enumerate() {
            opp_hand[i] = (*opt)?;
        }
        Some(Self::from_bot_view_with_opp_hand(view, &opp_hand[..count]))
    }

    /// Construct from raw board and hands (handy for differential tests against `ttt-core`).
    #[allow(clippy::too_many_arguments)]
    pub fn from_raw(
        board: &[Option<ttt_core::BoardCell>; 9],
        cell_elements: &[Element; 9],
        player_hand: &[CardId],
        opponent_hand: &[CardId],
        turn: Owner,
        rules: RuleFlags,
        profile: RuleProfile,
        trade_rule: TradeRule,
        sd_round: u8,
    ) -> Self {
        let mut cells_card = [EMPTY_CELL; 9];
        let mut cells_owner_mask = 0u16;
        let mut cells_occ_mask = 0u16;
        let mut cells_init_mask = 0u16;
        let mut cell_elem = [0u8; 9];
        let mut ply = 0u8;

        for i in 0..9 {
            cell_elem[i] = cell_elements[i] as u8;
            if let Some(bc) = board[i] {
                cells_card[i] = bc.card_id;
                cells_occ_mask |= 1u16 << i;
                if bc.owner == Owner::Player {
                    cells_owner_mask |= 1u16 << i;
                }
                if bc.initial_owner == Owner::Player {
                    cells_init_mask |= 1u16 << i;
                }
                ply += 1;
            }
        }

        let mut hands = [[EMPTY_CELL; 5]; 2];
        let mut hand_mask = [0u8; 2];
        let mut hand_init_mask = [0u8; 2];

        for (slot, &cid) in opponent_hand.iter().take(5).enumerate() {
            hands[0][slot] = cid;
            hand_mask[0] |= 1u8 << slot;
        }
        for (slot, &cid) in player_hand.iter().take(5).enumerate() {
            hands[1][slot] = cid;
            hand_mask[1] |= 1u8 << slot;
            hand_init_mask[1] |= 1u8 << slot;
        }

        let mut st = Self {
            zobrist: 0,
            cells_owner_mask,
            cells_occ_mask,
            cells_init_mask,
            hand_mask,
            cells_card,
            cell_elem,
            hands,
            hand_init_mask,
            turn: turn as u8,
            ply,
            rules: rules.0,
            profile: profile_to_u8(profile),
            trade_rule: trade_rule as u8,
            sd_round,
        };
        st.zobrist = st.compute_zobrist();
        st
    }

    /// Recompute the full Zobrist hash from scratch.
    pub fn compute_zobrist(&self) -> u64 {
        let zt = zobrist_tables();
        let mut h = 0u64;

        let mut occ = self.cells_occ_mask;
        while occ != 0 {
            let cell = occ.trailing_zeros() as usize;
            let cid = usize::from(self.cells_card[cell]);
            let owner = ((self.cells_owner_mask >> cell) & 1) as usize;
            h ^= zt.cell[cell][cid][owner];
            occ &= occ - 1;
        }

        for side in 0..2usize {
            let mask = self.hand_mask[side];
            if mask == 0 {
                continue;
            }
            let mut counted = [false; 5];
            for s in 0..5usize {
                if (mask & (1u8 << s)) == 0 || counted[s] {
                    continue;
                }
                let cid = self.hands[side][s];
                let mut count = 1usize;
                counted[s] = true;
                for t in (s + 1)..5 {
                    if (mask & (1u8 << t)) != 0 && self.hands[side][t] == cid {
                        counted[t] = true;
                        count += 1;
                    }
                }
                h ^= zt.hand_copy[side][usize::from(cid)][count];
            }
        }

        if self.turn == 1 {
            h ^= zt.turn;
        }
        h
    }

    /// Count remaining copies of `card_id` in `side`'s hand (`0..=5`).
    #[inline]
    fn count_card_in_hand(&self, side: usize, card_id: u8) -> usize {
        let mut mask = self.hand_mask[side];
        let mut count = 0usize;
        while mask != 0 {
            let s = mask.trailing_zeros() as usize;
            if self.hands[side][s] == card_id {
                count += 1;
            }
            mask &= mask - 1;
        }
        count
    }

    #[inline]
    pub const fn is_occupied(&self, cell: u8) -> bool {
        (self.cells_occ_mask & (1u16 << cell)) != 0
    }

    /// Owner (`0 = Opponent, 1 = Player`) of an occupied cell.
    #[inline]
    pub const fn cell_owner(&self, cell: u8) -> u8 {
        ((self.cells_owner_mask >> cell) & 1) as u8
    }

    /// Score of `side` (`0 = Opponent, 1 = Player`): board cards owned + remaining hand count.
    #[inline]
    pub const fn score(&self, side: u8) -> u8 {
        let board_owned = if side == 1 {
            (self.cells_owner_mask & self.cells_occ_mask).count_ones() as u8
        } else {
            ((!self.cells_owner_mask) & self.cells_occ_mask).count_ones() as u8
        };
        board_owned + self.hand_mask[side as usize].count_ones() as u8
    }

    /// Net card differential from `self.turn`'s perspective (`my_score - opp_score`, in `-8..=+8`).
    #[inline]
    pub const fn score_diff_for_turn(&self) -> i8 {
        let my = self.score(self.turn) as i8;
        let opp = self.score(self.turn ^ 1) as i8;
        my - opp
    }

    /// Generate deduplicated legal moves into `out` and return the count.
    ///
    /// Duplicate-card pruning: if two unused hand slots hold the exact same `card_id`
    /// (and same `initial_owner` when Sudden Death + Direct), only the first unused slot
    /// is expanded, losslessly cutting branching factor on Random / duplicate hands.
    pub fn generate_moves(&self, out: &mut [FastMove; 45]) -> usize {
        if self.ply >= 9 {
            return 0;
        }
        let side = usize::from(self.turn);
        let hand_mask = self.hand_mask[side];
        let empty_mask = (!self.cells_occ_mask) & 0x01FF;
        if hand_mask == 0 || empty_mask == 0 {
            return 0;
        }

        let track_init = self.trade_rule == (TradeRule::Direct as u8) && self.sd_round > 0;
        let mut seen_keys = [0u16; 5];
        let mut seen_len = 0usize;
        let mut count = 0usize;

        let mut hm = hand_mask;
        while hm != 0 {
            let slot_bit = hm.trailing_zeros() as u8;
            hm &= hm - 1;

            let cid = self.hands[side][usize::from(slot_bit)];
            let key = if track_init {
                u16::from(cid) | (u16::from((self.hand_init_mask[side] >> slot_bit) & 1) << 8)
            } else {
                u16::from(cid)
            };

            let mut dup = false;
            for &prev in &seen_keys[..seen_len] {
                if prev == key {
                    dup = true;
                    break;
                }
            }
            if dup {
                continue;
            }
            seen_keys[seen_len] = key;
            seen_len += 1;

            let mut em = empty_mask;
            while em != 0 {
                let cell = em.trailing_zeros() as u8;
                em &= em - 1;
                out[count] = FastMove::new(slot_bit, cell);
                count += 1;
            }
        }
        count
    }

    /// Apply `mv` in place with exact PS1 / ModernStrict rule resolution and incremental Zobrist update.
    pub fn apply_move(&mut self, mv: FastMove, cat: &FastCatalog) -> FastMoveSummary {
        let zt = zobrist_tables();
        let actor = self.turn;
        let actor_usize = usize::from(actor);
        let slot_bit = mv.slot_bit();
        let cell = mv.cell();
        let cell_usize = usize::from(cell);
        let cell_bit = 1u16 << cell;

        debug_assert!((self.hand_mask[actor_usize] & (1u8 << slot_bit)) != 0);
        debug_assert!((self.cells_occ_mask & cell_bit) == 0);

        let card_id = self.hands[actor_usize][usize::from(slot_bit)];
        let card_usize = usize::from(card_id);

        // Update hand multiset Zobrist before removing the slot bit.
        let old_copies = self.count_card_in_hand(actor_usize, card_id);
        self.hand_mask[actor_usize] &= !(1u8 << slot_bit);
        self.zobrist ^= zt.hand_copy[actor_usize][card_usize][old_copies]
            ^ zt.hand_copy[actor_usize][card_usize][old_copies - 1];

        // Place card on board.
        self.cells_card[cell_usize] = card_id;
        self.cells_occ_mask |= cell_bit;
        if actor == 1 {
            self.cells_owner_mask |= cell_bit;
        } else {
            self.cells_owner_mask &= !cell_bit;
        }
        let init_is_player = ((self.hand_init_mask[actor_usize] >> slot_bit) & 1) != 0;
        if init_is_player {
            self.cells_init_mask |= cell_bit;
        } else {
            self.cells_init_mask &= !cell_bit;
        }
        self.zobrist ^= zt.cell[cell_usize][card_usize][actor_usize];

        let rules = self.rules;
        let profile = self.profile;
        let my_ranks = cat.ranks[card_usize];
        let my_mod = fast_elem_mod(rules, cat.elem[card_usize], self.cell_elem[cell_usize]);

        let mut initial_flips_mask = 0u16;
        let mut special_flips_mask = 0u16;

        // 1. Same (raw ranks only; ignores element_mod).
        let mut triggered_same = false;
        if (rules & RuleFlags::SAME) != 0 {
            let same_wall = (rules & RuleFlags::SAME_WALL) != 0;
            let mut match_count = 0u8;

            for dir in 0..4usize {
                let nbr = NEIGHBORS[cell_usize][dir];
                if nbr != EMPTY_CELL {
                    if (self.cells_occ_mask & (1u16 << nbr)) != 0 {
                        let nbr_cid = usize::from(self.cells_card[usize::from(nbr)]);
                        if my_ranks[dir] == cat.ranks[nbr_cid][dir ^ 1] {
                            match_count += 1;
                        }
                    }
                } else if same_wall && my_ranks[dir] == 10 {
                    match_count += 1;
                }
            }

            if match_count >= 2 {
                for dir in 0..4usize {
                    let nbr = NEIGHBORS[cell_usize][dir];
                    if nbr != EMPTY_CELL {
                        let nbr_bit = 1u16 << nbr;
                        if (self.cells_occ_mask & nbr_bit) != 0 && self.cell_owner(nbr) != actor {
                            let nbr_cid = usize::from(self.cells_card[usize::from(nbr)]);
                            let nbr_raw = cat.ranks[nbr_cid][dir ^ 1];
                            let captures = if profile == PROFILE_PS1 {
                                my_ranks[dir] >= nbr_raw
                            } else {
                                my_ranks[dir] == nbr_raw
                            };
                            if captures {
                                triggered_same = true;
                                initial_flips_mask |= nbr_bit;
                                special_flips_mask |= nbr_bit;
                            }
                        }
                    }
                }
            }
        }

        // 2. Plus (raw ranks only; ignores element_mod; runs even if Same triggered).
        let mut triggered_plus = false;
        if (rules & RuleFlags::PLUS) != 0 {
            let mut sum_counts = [0u8; 21];
            let mut dir_nbr = [EMPTY_CELL; 4];
            let mut dir_enemy = [false; 4];
            let mut dir_sum = [0u8; 4];
            let mut max_count = 0u8;
            let mut winning_sum = 0u8;

            // Fixed PS1 direction order: 0=Up, 1=Down, 2=Left, 3=Right.
            for dir in 0..4usize {
                let nbr = NEIGHBORS[cell_usize][dir];
                if nbr != EMPTY_CELL && (self.cells_occ_mask & (1u16 << nbr)) != 0 {
                    let nbr_cid = usize::from(self.cells_card[usize::from(nbr)]);
                    let sum = my_ranks[dir] + cat.ranks[nbr_cid][dir ^ 1];
                    dir_nbr[dir] = nbr;
                    dir_enemy[dir] = self.cell_owner(nbr) != actor;
                    dir_sum[dir] = sum;
                    let cnt = sum_counts[usize::from(sum)] + 1;
                    sum_counts[usize::from(sum)] = cnt;
                    if cnt > max_count {
                        max_count = cnt;
                        winning_sum = sum;
                    }
                }
            }

            if profile == PROFILE_PS1 {
                if max_count >= 2 {
                    for dir in 0..4usize {
                        let nbr = dir_nbr[dir];
                        if nbr != EMPTY_CELL && dir_enemy[dir] && dir_sum[dir] == winning_sum {
                            triggered_plus = true;
                            let nbr_bit = 1u16 << nbr;
                            initial_flips_mask |= nbr_bit;
                            special_flips_mask |= nbr_bit;
                        }
                    }
                }
            } else {
                for dir in 0..4usize {
                    let nbr = dir_nbr[dir];
                    if nbr != EMPTY_CELL
                        && dir_enemy[dir]
                        && sum_counts[usize::from(dir_sum[dir])] >= 2
                    {
                        triggered_plus = true;
                        let nbr_bit = 1u16 << nbr;
                        initial_flips_mask |= nbr_bit;
                        special_flips_mask |= nbr_bit;
                    }
                }
            }
        }

        // 3. Basic capture (effective values 0..=11, unclamped).
        for dir in 0..4usize {
            let nbr = NEIGHBORS[cell_usize][dir];
            if nbr != EMPTY_CELL {
                let nbr_bit = 1u16 << nbr;
                if (self.cells_occ_mask & nbr_bit) != 0 && self.cell_owner(nbr) != actor {
                    let nbr_u = usize::from(nbr);
                    let nbr_cid = usize::from(self.cells_card[nbr_u]);
                    let nbr_mod = fast_elem_mod(rules, cat.elem[nbr_cid], self.cell_elem[nbr_u]);
                    let my_eff = my_ranks[dir] as i8 + my_mod;
                    let nbr_eff = cat.ranks[nbr_cid][dir ^ 1] as i8 + nbr_mod;
                    if my_eff > nbr_eff {
                        initial_flips_mask |= nbr_bit;
                    }
                }
            }
        }

        // Commit Phase 1 flips + incremental Zobrist update.
        let mut total_flips = initial_flips_mask.count_ones() as u8;
        if initial_flips_mask != 0 {
            self.cells_owner_mask ^= initial_flips_mask;
            let mut m = initial_flips_mask;
            while m != 0 {
                let c = m.trailing_zeros() as usize;
                let cid = usize::from(self.cells_card[c]);
                self.zobrist ^= zt.cell[c][cid][0] ^ zt.cell[c][cid][1];
                m &= m - 1;
            }
        }

        // 4. Synchronous BFS Combo waves (iff Same or Plus captured >= 1 enemy).
        if triggered_same || triggered_plus {
            let mut frontier = if profile == PROFILE_PS1 {
                initial_flips_mask
            } else {
                special_flips_mask
            };

            while frontier != 0 {
                let mut next_wave = 0u16;
                let mut f = frontier;
                while f != 0 {
                    let seed = f.trailing_zeros() as usize;
                    f &= f - 1;

                    let seed_cid = usize::from(self.cells_card[seed]);
                    let seed_ranks = cat.ranks[seed_cid];
                    let seed_mod = fast_elem_mod(rules, cat.elem[seed_cid], self.cell_elem[seed]);

                    for dir in 0..4usize {
                        let nbr = NEIGHBORS[seed][dir];
                        if nbr != EMPTY_CELL {
                            let nbr_bit = 1u16 << nbr;
                            if (self.cells_occ_mask & nbr_bit) != 0
                                && (next_wave & nbr_bit) == 0
                                && self.cell_owner(nbr) != actor
                            {
                                let nbr_u = usize::from(nbr);
                                let nbr_cid = usize::from(self.cells_card[nbr_u]);
                                let nbr_mod =
                                    fast_elem_mod(rules, cat.elem[nbr_cid], self.cell_elem[nbr_u]);
                                let my_eff = seed_ranks[dir] as i8 + seed_mod;
                                let nbr_eff = cat.ranks[nbr_cid][dir ^ 1] as i8 + nbr_mod;
                                if my_eff > nbr_eff {
                                    next_wave |= nbr_bit;
                                }
                            }
                        }
                    }
                }

                if next_wave == 0 {
                    break;
                }

                total_flips += next_wave.count_ones() as u8;
                self.cells_owner_mask ^= next_wave;
                let mut m = next_wave;
                while m != 0 {
                    let c = m.trailing_zeros() as usize;
                    let cid = usize::from(self.cells_card[c]);
                    self.zobrist ^= zt.cell[c][cid][0] ^ zt.cell[c][cid][1];
                    m &= m - 1;
                }
                frontier = next_wave;
            }
        }

        self.ply += 1;
        self.turn ^= 1;
        self.zobrist ^= zt.turn;

        debug_assert_eq!(self.zobrist, self.compute_zobrist());

        FastMoveSummary {
            total_flips,
            triggered_same,
            triggered_plus,
        }
    }
}
