// SPDX-License-Identifier: GPL-3.0-only
//! `TTPos` single-line ASCII position notation (Contract 4).
//!
//! Grammar:
//! `<board9>/<elements9> <turn> <rules_hex>:<profile>:<trade> <sd_round> <p_hand> <o_hand>`

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bot_view::BotView;
use crate::cards::CARD_COUNT;
use crate::state::{BoardCell, HandEntry, MatchState};
use crate::types::{CardId, Element, Owner, RuleFlags, RuleProfile, TradeRule};

/// A single hand entry inside a `TTPos` string (either revealed card ID or `?` hidden card).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TTPosHandCard {
    Unknown,
    Known {
        card_id: CardId,
        initial_owner: Owner,
    },
}

/// Errors returned while parsing or converting `TTPos` strings.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TTPosError {
    #[error("invalid TTPos field count: expected 6 whitespace-separated fields, got {0}")]
    InvalidFieldCount(usize),
    #[error("board/elements field must contain a single '/' separator")]
    MissingBoardElementSeparator,
    #[error("board must contain exactly 9 comma-separated cells, got {0}")]
    InvalidBoardCellCount(usize),
    #[error("invalid board cell token '{0}'")]
    InvalidBoardCell(String),
    #[error("elements field must be exactly 9 characters, got {0}")]
    InvalidElementsLength(usize),
    #[error("invalid element code '{0}'")]
    InvalidElementChar(char),
    #[error("invalid turn token '{0}' (expected 'B' or 'R')")]
    InvalidTurn(String),
    #[error("invalid rules specification '{0}' (expected <hex>:<ps1|mod>:<trade>)")]
    InvalidRulesSpec(String),
    #[error("invalid rules hex value '{0}'")]
    InvalidRulesHex(String),
    #[error("rules hex {0:#04x} sets unsupported reserved bits")]
    UnsupportedRuleBits(u8),
    #[error("invalid rule profile '{0}' (expected 'ps1' or 'mod')")]
    InvalidProfile(String),
    #[error("invalid trade rule '{0}' (expected none|one|diff|dir|all)")]
    InvalidTradeRule(String),
    #[error("invalid sudden death round '{0}'")]
    InvalidSuddenDeathRound(String),
    #[error("hand contains too many cards ({0}, max 5)")]
    HandTooLarge(usize),
    #[error("invalid hand card token '{0}'")]
    InvalidHandCard(String),
    #[error("card id {0} out of valid range 0..110")]
    CardIdOutOfRange(u16),
    #[error("cannot build complete MatchState from TTPos containing hidden '?' cards")]
    ContainsUnknownCards,
    #[error("cannot build BotView for {0:?} when its own hand contains hidden '?' cards")]
    OwnHandContainsUnknown(Owner),
    #[error("invalid total card count {total} (expected 10 across board and both hands)")]
    InvalidTotalCardCount { total: usize },
    #[error("hand sizes ({player} vs {opponent}) inconsistent with ply {ply} and turn {turn:?}")]
    InconsistentTurnParity {
        ply: usize,
        turn: Owner,
        player: usize,
        opponent: usize,
    },
}

/// Structured representation of a `TTPos` string (supports both open and `?` hidden hands).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TTPos {
    pub board: [Option<BoardCell>; 9],
    pub cell_elements: [Element; 9],
    pub turn: Owner,
    pub rules: RuleFlags,
    pub profile: RuleProfile,
    pub trade_rule: TradeRule,
    pub sudden_death_round: u8,
    pub player_hand: Vec<TTPosHandCard>,
    pub opponent_hand: Vec<TTPosHandCard>,
}

impl TTPos {
    /// Parse a `TTPos` ASCII string according to Contract 4.
    pub fn parse(input: &str) -> Result<Self, TTPosError> {
        let fields: Vec<&str> = input.split_whitespace().collect();
        if fields.len() != 6 {
            return Err(TTPosError::InvalidFieldCount(fields.len()));
        }

        // Field 0: <board9>/<elements9>
        let (board_str, elem_str) = fields[0]
            .split_once('/')
            .ok_or(TTPosError::MissingBoardElementSeparator)?;
        if elem_str.contains('/') {
            return Err(TTPosError::MissingBoardElementSeparator);
        }

        let board = parse_board(board_str)?;
        let cell_elements = parse_elements(elem_str)?;

        // Field 1: <turn>
        let turn = parse_turn(fields[1])?;

        // Field 2: <rules_hex>:<profile>:<trade>
        let (rules, profile, trade_rule) = parse_rules_spec(fields[2])?;

        // Field 3: <sd_round>
        let sudden_death_round = fields[3]
            .parse::<u8>()
            .map_err(|_| TTPosError::InvalidSuddenDeathRound(fields[3].to_owned()))?;

        // Fields 4 & 5: <p_hand> <o_hand>
        let player_hand = parse_hand(fields[4], Owner::Player)?;
        let opponent_hand = parse_hand(fields[5], Owner::Opponent)?;

        Ok(Self {
            board,
            cell_elements,
            turn,
            rules,
            profile,
            trade_rule,
            sudden_death_round,
            player_hand,
            opponent_hand,
        })
    }

    /// Build a complete `TTPos` from an authoritative [`MatchState`].
    pub fn from_match_state(state: &MatchState) -> Self {
        let player_hand = state
            .hand(Owner::Player)
            .iter()
            .map(|e| TTPosHandCard::Known {
                card_id: e.card_id,
                initial_owner: e.initial_owner,
            })
            .collect();
        let opponent_hand = state
            .hand(Owner::Opponent)
            .iter()
            .map(|e| TTPosHandCard::Known {
                card_id: e.card_id,
                initial_owner: e.initial_owner,
            })
            .collect();

        Self {
            board: *state.board(),
            cell_elements: *state.cell_elements(),
            turn: state.turn(),
            rules: state.rules(),
            profile: state.profile(),
            trade_rule: state.trade_rule(),
            sudden_death_round: state.sudden_death_round(),
            player_hand,
            opponent_hand,
        }
    }

    /// Build an information-isolated `TTPos` from a [`BotView`] (emitting `?` for hidden cards).
    pub fn from_bot_view(view: &BotView) -> Self {
        let my_cards: Vec<TTPosHandCard> = view
            .my_hand
            .iter()
            .map(|&card_id| TTPosHandCard::Known {
                card_id,
                initial_owner: view.side,
            })
            .collect();

        let opp_cards: Vec<TTPosHandCard> = view
            .opp_known_cards
            .iter()
            .map(|opt| match opt {
                Some(card_id) => TTPosHandCard::Known {
                    card_id: *card_id,
                    initial_owner: view.side.flip(),
                },
                None => TTPosHandCard::Unknown,
            })
            .collect();

        let (player_hand, opponent_hand) = match view.side {
            Owner::Player => (my_cards, opp_cards),
            Owner::Opponent => (opp_cards, my_cards),
        };

        Self {
            board: view.board,
            cell_elements: view.cell_elements,
            turn: view.turn,
            rules: view.rules,
            profile: view.profile,
            trade_rule: view.trade_rule,
            sudden_death_round: view.sudden_death_round,
            player_hand,
            opponent_hand,
        }
    }

    /// Convert a complete (no `?`) `TTPos` into an executable [`MatchState`].
    pub fn into_match_state(&self, rng_seed: u32) -> Result<MatchState, TTPosError> {
        let mut p_entries = Vec::with_capacity(self.player_hand.len());
        for &card in &self.player_hand {
            match card {
                TTPosHandCard::Unknown => return Err(TTPosError::ContainsUnknownCards),
                TTPosHandCard::Known {
                    card_id,
                    initial_owner,
                } => p_entries.push(HandEntry {
                    card_id,
                    initial_owner,
                    revealed: false,
                }),
            }
        }

        let mut o_entries = Vec::with_capacity(self.opponent_hand.len());
        for &card in &self.opponent_hand {
            match card {
                TTPosHandCard::Unknown => return Err(TTPosError::ContainsUnknownCards),
                TTPosHandCard::Known {
                    card_id,
                    initial_owner,
                } => o_entries.push(HandEntry {
                    card_id,
                    initial_owner,
                    revealed: false,
                }),
            }
        }

        let ply = self.board.iter().filter(|c| c.is_some()).count();
        let total = ply + p_entries.len() + o_entries.len();
        if total != 10 {
            return Err(TTPosError::InvalidTotalCardCount { total });
        }

        let first_turn = if ply % 2 == 0 {
            if p_entries.len() != o_entries.len() {
                return Err(TTPosError::InconsistentTurnParity {
                    ply,
                    turn: self.turn,
                    player: p_entries.len(),
                    opponent: o_entries.len(),
                });
            }
            self.turn
        } else {
            let expected_first = self.turn.flip();
            let (first_len, second_len) = match expected_first {
                Owner::Player => (p_entries.len(), o_entries.len()),
                Owner::Opponent => (o_entries.len(), p_entries.len()),
            };
            if second_len != first_len + 1 {
                return Err(TTPosError::InconsistentTurnParity {
                    ply,
                    turn: self.turn,
                    player: p_entries.len(),
                    opponent: o_entries.len(),
                });
            }
            expected_first
        };

        Ok(MatchState::from_raw_position(
            rng_seed,
            self.rules,
            self.profile,
            self.trade_rule,
            self.sudden_death_round,
            first_turn,
            self.turn,
            self.board,
            self.cell_elements,
            p_entries,
            o_entries,
        ))
    }

    /// Convert this `TTPos` (including `?` hidden opponent cards) into a [`BotView`] for `side`.
    pub fn to_bot_view(&self, side: Owner) -> Result<BotView, TTPosError> {
        let (my_raw, opp_raw) = match side {
            Owner::Player => (&self.player_hand, &self.opponent_hand),
            Owner::Opponent => (&self.opponent_hand, &self.player_hand),
        };

        let mut my_hand = Vec::with_capacity(my_raw.len());
        for &entry in my_raw {
            match entry {
                TTPosHandCard::Known { card_id, .. } => my_hand.push(card_id),
                TTPosHandCard::Unknown => return Err(TTPosError::OwnHandContainsUnknown(side)),
            }
        }

        let opp_known_cards: Vec<Option<CardId>> = opp_raw
            .iter()
            .map(|&entry| match entry {
                TTPosHandCard::Known { card_id, .. } => Some(card_id),
                TTPosHandCard::Unknown => None,
            })
            .collect();

        let ply = self.board.iter().filter(|c| c.is_some()).count() as u8;

        Ok(BotView {
            side,
            turn: self.turn,
            ply,
            sudden_death_round: self.sudden_death_round,
            rules: self.rules,
            profile: self.profile,
            trade_rule: self.trade_rule,
            board: self.board,
            cell_elements: self.cell_elements,
            my_hand,
            opp_hand_count: opp_known_cards.len() as u8,
            opp_known_cards,
            opp_pool_prior: None,
        })
    }
}

impl FromStr for TTPos {
    type Err = TTPosError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for TTPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // <board9>
        for (i, cell) in self.board.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            match cell {
                None => f.write_str(".")?,
                Some(bc) => {
                    write!(f, "{}{:03}", bc.owner.to_ttpos_char(), bc.card_id)?;
                    if bc.initial_owner != bc.owner {
                        write!(f, ":{}", bc.initial_owner.to_ttpos_origin_char())?;
                    }
                }
            }
        }

        // /<elements9>
        f.write_str("/")?;
        for &elem in &self.cell_elements {
            write!(f, "{}", elem.to_ttpos_char())?;
        }

        // <turn> <rules_hex>:<profile>:<trade> <sd_round>
        write!(
            f,
            " {} {:02x}:{}:{} {} ",
            self.turn.to_ttpos_char(),
            self.rules.0,
            self.profile.to_ttpos_str(),
            self.trade_rule.to_ttpos_str(),
            self.sudden_death_round
        )?;

        // <p_hand>
        fmt_hand(f, &self.player_hand, Owner::Player)?;
        f.write_str(" ")?;
        // <o_hand>
        fmt_hand(f, &self.opponent_hand, Owner::Opponent)
    }
}

fn fmt_hand(f: &mut fmt::Formatter<'_>, hand: &[TTPosHandCard], side: Owner) -> fmt::Result {
    if hand.is_empty() {
        return f.write_str("-");
    }
    for (i, &card) in hand.iter().enumerate() {
        if i > 0 {
            f.write_str(",")?;
        }
        match card {
            TTPosHandCard::Unknown => f.write_str("?")?,
            TTPosHandCard::Known {
                card_id,
                initial_owner,
            } => {
                write!(f, "{card_id}")?;
                if initial_owner != side {
                    write!(f, ":{}", initial_owner.to_ttpos_origin_char())?;
                }
            }
        }
    }
    Ok(())
}

fn parse_board(s: &str) -> Result<[Option<BoardCell>; 9], TTPosError> {
    let tokens: Vec<&str> = s.split(',').collect();
    if tokens.len() != 9 {
        return Err(TTPosError::InvalidBoardCellCount(tokens.len()));
    }
    let mut board = [None; 9];
    for (idx, &tok) in tokens.iter().enumerate() {
        if tok == "." {
            continue;
        }
        let (main, origin_opt) = match tok.split_once(':') {
            Some((m, o)) => (m, Some(o)),
            None => (tok, None),
        };
        let mut chars = main.chars();
        let owner_char = chars
            .next()
            .ok_or_else(|| TTPosError::InvalidBoardCell(tok.to_owned()))?;
        let owner = Owner::from_ttpos_char(owner_char)
            .ok_or_else(|| TTPosError::InvalidBoardCell(tok.to_owned()))?;
        let id_str = chars.as_str();
        if id_str.is_empty() || !id_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(TTPosError::InvalidBoardCell(tok.to_owned()));
        }
        let raw_id: u16 = id_str
            .parse()
            .map_err(|_| TTPosError::InvalidBoardCell(tok.to_owned()))?;
        if usize::from(raw_id) >= CARD_COUNT {
            return Err(TTPosError::CardIdOutOfRange(raw_id));
        }

        let initial_owner = match origin_opt {
            None => owner,
            Some(o) => {
                let mut oc = o.chars();
                let ch = oc
                    .next()
                    .ok_or_else(|| TTPosError::InvalidBoardCell(tok.to_owned()))?;
                if oc.next().is_some() {
                    return Err(TTPosError::InvalidBoardCell(tok.to_owned()));
                }
                Owner::from_ttpos_origin_char(ch)
                    .ok_or_else(|| TTPosError::InvalidBoardCell(tok.to_owned()))?
            }
        };

        board[idx] = Some(BoardCell {
            card_id: raw_id as CardId,
            owner,
            initial_owner,
        });
    }
    Ok(board)
}

fn parse_elements(s: &str) -> Result<[Element; 9], TTPosError> {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() != 9 {
        return Err(TTPosError::InvalidElementsLength(chars.len()));
    }
    let mut elements = [Element::None; 9];
    for (idx, ch) in chars.into_iter().enumerate() {
        elements[idx] = Element::from_ttpos_char(ch).ok_or(TTPosError::InvalidElementChar(ch))?;
    }
    Ok(elements)
}

fn parse_turn(s: &str) -> Result<Owner, TTPosError> {
    match s {
        "B" => Ok(Owner::Player),
        "R" => Ok(Owner::Opponent),
        _ => Err(TTPosError::InvalidTurn(s.to_owned())),
    }
}

fn parse_rules_spec(s: &str) -> Result<(RuleFlags, RuleProfile, TradeRule), TTPosError> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        return Err(TTPosError::InvalidRulesSpec(s.to_owned()));
    }
    let hex = parts[0];
    if hex.is_empty() || hex.len() > 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(TTPosError::InvalidRulesHex(hex.to_owned()));
    }
    let bits =
        u8::from_str_radix(hex, 16).map_err(|_| TTPosError::InvalidRulesHex(hex.to_owned()))?;
    if (bits & !RuleFlags::VALID_MASK) != 0 {
        return Err(TTPosError::UnsupportedRuleBits(bits));
    }
    let profile = RuleProfile::from_ttpos_str(parts[1])
        .ok_or_else(|| TTPosError::InvalidProfile(parts[1].to_owned()))?;
    let trade_rule = TradeRule::from_ttpos_str(parts[2])
        .ok_or_else(|| TTPosError::InvalidTradeRule(parts[2].to_owned()))?;
    Ok((RuleFlags::from_bits(bits), profile, trade_rule))
}

fn parse_hand(s: &str, default_owner: Owner) -> Result<Vec<TTPosHandCard>, TTPosError> {
    if s == "-" {
        return Ok(Vec::new());
    }
    let tokens: Vec<&str> = s.split(',').collect();
    if tokens.len() > 5 {
        return Err(TTPosError::HandTooLarge(tokens.len()));
    }
    let mut hand = Vec::with_capacity(tokens.len());
    for tok in tokens {
        if tok == "?" {
            hand.push(TTPosHandCard::Unknown);
            continue;
        }
        let (id_str, origin_opt) = match tok.split_once(':') {
            Some((m, o)) => (m, Some(o)),
            None => (tok, None),
        };
        if id_str.is_empty() || !id_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(TTPosError::InvalidHandCard(tok.to_owned()));
        }
        let raw_id: u16 = id_str
            .parse()
            .map_err(|_| TTPosError::InvalidHandCard(tok.to_owned()))?;
        if usize::from(raw_id) >= CARD_COUNT {
            return Err(TTPosError::CardIdOutOfRange(raw_id));
        }
        let initial_owner = match origin_opt {
            None => default_owner,
            Some(o) => {
                let mut oc = o.chars();
                let ch = oc
                    .next()
                    .ok_or_else(|| TTPosError::InvalidHandCard(tok.to_owned()))?;
                if oc.next().is_some() {
                    return Err(TTPosError::InvalidHandCard(tok.to_owned()));
                }
                Owner::from_ttpos_origin_char(ch)
                    .ok_or_else(|| TTPosError::InvalidHandCard(tok.to_owned()))?
            }
        };
        hand.push(TTPosHandCard::Known {
            card_id: raw_id as CardId,
            initial_owner,
        });
    }
    Ok(hand)
}
