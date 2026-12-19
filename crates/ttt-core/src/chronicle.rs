// SPDX-License-Identifier: GPL-3.0-only
//! Card performance statistics and bounded player-facing rare-card history.

use std::cmp::Ordering;
use std::collections::{BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::{CARD_COUNT, CardCatalog, FIRST_RARE_CARD_ID, PUPU_CARD_ID};
use crate::replay::{ReplayError, ReplayRecord};
use crate::state::{BoardCell, MatchOutcome, MoveResolution};
use crate::types::CardId;

pub const RARE_CARD_TIMELINE_LIMIT: usize = 200;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CardStatsRecord {
    pub times_played: u32,
    pub matches_won_with: u32,
    pub matches_lost_with: u32,
    pub captures_made: u32,
    pub times_flipped: u32,
    pub same_triggers: u32,
    pub plus_triggers: u32,
}

impl CardStatsRecord {
    /// Percentage of decisive match appearances won, excluding draws.
    pub fn win_rate_pct(&self) -> Option<f32> {
        let total = u64::from(self.matches_won_with) + u64::from(self.matches_lost_with);
        (total > 0).then(|| self.matches_won_with as f32 * 100.0 / total as f32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RareCardEventKind {
    Acquired,
    LostToNpc,
    GivenToQueen,
    Recovered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RareCardTimelineEntry {
    pub sequence: u64,
    pub card_id: CardId,
    pub kind: RareCardEventKind,
    #[serde(default)]
    pub region_id: Option<String>,
    #[serde(default)]
    pub npc_id: Option<String>,
}

/// Numeric stats sort descending, IDs ascending; equal values tie-break by ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChronicleSort {
    TimesPlayed,
    WinRate,
    CapturesMade,
    CardId,
}

#[derive(Debug, Error)]
pub enum ChronicleError {
    #[error("card {0} is not a rare singleton")]
    NotRareCard(CardId),
    #[error("a completed replay is required for chronicle import")]
    UnfinishedReplay,
    #[error(transparent)]
    Replay(#[from] ReplayError),
}

/// Aggregates actual appearances on both sides of each recorded match. A card
/// played multiple times by the same side counts once for that side's W/L,
/// including across Sudden Death rounds. A card played by both sides can earn
/// one win and one loss in a decisive match. Capture credit follows the actual
/// attacking card, including each Combo link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardChronicle {
    #[serde(default = "empty_card_stats")]
    stats: Vec<CardStatsRecord>,
    #[serde(default)]
    played_this_match: [BTreeSet<CardId>; 2],
    #[serde(default)]
    rare_timeline: VecDeque<RareCardTimelineEntry>,
    #[serde(default)]
    last_sequence: u64,
}

fn empty_card_stats() -> Vec<CardStatsRecord> {
    vec![CardStatsRecord::default(); CARD_COUNT]
}

impl Default for CardChronicle {
    fn default() -> Self {
        Self {
            stats: empty_card_stats(),
            played_this_match: Default::default(),
            rare_timeline: VecDeque::new(),
            last_sequence: 0,
        }
    }
}

impl CardChronicle {
    pub fn card_stats(&self, card_id: CardId) -> Option<&CardStatsRecord> {
        self.stats.get(usize::from(card_id))
    }

    /// Record one actually executed ply. The pre-move board is needed to attribute
    /// captured cards and the source of each directional flip.
    pub fn record_ply_resolution(
        &mut self,
        resolution: &MoveResolution,
        board_before: &[Option<BoardCell>; 9],
    ) {
        let played = &mut self.stats[usize::from(resolution.card_id)];
        played.times_played = played.times_played.saturating_add(1);
        played.same_triggers = played
            .same_triggers
            .saturating_add(u32::from(resolution.triggered_same));
        played.plus_triggers = played
            .plus_triggers
            .saturating_add(u32::from(resolution.triggered_plus));
        self.played_this_match[resolution.actor.index()].insert(resolution.card_id);

        for flip in resolution
            .initial_flips
            .iter()
            .chain(resolution.combo_waves.iter().flatten())
        {
            let victim =
                board_before[usize::from(flip.cell)].expect("flip targets an existing card");
            let source_cell = flip
                .from_direction()
                .expect("valid flip direction")
                .neighbor(flip.cell)
                .expect("flip source is on board");
            let source_id = if source_cell == resolution.cell {
                resolution.card_id
            } else {
                board_before[usize::from(source_cell)]
                    .expect("combo source is an existing card")
                    .card_id
            };
            let captured = &mut self.stats[usize::from(victim.card_id)];
            captured.times_flipped = captured.times_flipped.saturating_add(1);
            let attacker = &mut self.stats[usize::from(source_id)];
            attacker.captures_made = attacker.captures_made.saturating_add(1);
        }
    }

    /// Settle the incrementally recorded plies once the entire match ends.
    /// Sudden Death intermediate rounds must not call this method.
    pub fn record_match_summary(&mut self, outcome: MatchOutcome) {
        if let MatchOutcome::Win(winner) = outcome {
            for &id in &self.played_this_match[winner.index()] {
                let record = &mut self.stats[usize::from(id)];
                record.matches_won_with = record.matches_won_with.saturating_add(1);
            }
            for &id in &self.played_this_match[winner.flip().index()] {
                let record = &mut self.stats[usize::from(id)];
                record.matches_lost_with = record.matches_lost_with.saturating_add(1);
            }
        }
        self.clear_pending_match();
    }

    /// Clear match participation after an abandoned match; observed plies remain counted.
    pub fn clear_pending_match(&mut self) {
        self.played_this_match = Default::default();
    }

    /// Import a complete replay atomically, using the same verified move resolutions
    /// as live accounting. Any separate pending live match is preserved.
    pub fn record_replay(
        &mut self,
        replay: &ReplayRecord,
        catalog: &CardCatalog,
    ) -> Result<(), ChronicleError> {
        let outcome = replay
            .final_outcome
            .ok_or(ChronicleError::UnfinishedReplay)?;
        let mut staged = self.clone();
        let pending = std::mem::take(&mut staged.played_this_match);
        replay.verify_with_resolutions(catalog, |resolution, board| {
            staged.record_ply_resolution(resolution, board)
        })?;
        staged.record_match_summary(outcome);
        staged.played_this_match = pending;
        *self = staged;
        Ok(())
    }

    /// Append a player-facing rare ownership event and retain the latest 200 entries.
    pub fn record_rare_event(
        &mut self,
        card_id: CardId,
        kind: RareCardEventKind,
        region_id: Option<String>,
        npc_id: Option<String>,
    ) -> Result<u64, ChronicleError> {
        if usize::from(card_id) >= CARD_COUNT
            || (card_id < FIRST_RARE_CARD_ID && card_id != PUPU_CARD_ID)
        {
            return Err(ChronicleError::NotRareCard(card_id));
        }
        self.last_sequence = self
            .last_sequence
            .checked_add(1)
            .expect("rare-event sequence exhausted");
        if self.rare_timeline.len() == RARE_CARD_TIMELINE_LIMIT {
            self.rare_timeline.pop_front();
        }
        self.rare_timeline.push_back(RareCardTimelineEntry {
            sequence: self.last_sequence,
            card_id,
            kind,
            region_id,
            npc_id,
        });
        Ok(self.last_sequence)
    }

    /// Chronological order (oldest to newest).
    pub fn rare_events(&self) -> &VecDeque<RareCardTimelineEntry> {
        &self.rare_timeline
    }

    pub fn rare_events_for(
        &self,
        card_id: CardId,
    ) -> impl DoubleEndedIterator<Item = &RareCardTimelineEntry> {
        self.rare_timeline
            .iter()
            .filter(move |event| event.card_id == card_id)
    }

    /// All 110 card IDs, including records with no appearances yet.
    pub fn sorted_cards(&self, sort: ChronicleSort) -> Vec<(CardId, &CardStatsRecord)> {
        let mut result: Vec<_> = self
            .stats
            .iter()
            .enumerate()
            .map(|(id, record)| (id as CardId, record))
            .collect();
        result.sort_by(|(left_id, left), (right_id, right)| {
            let order = match sort {
                ChronicleSort::TimesPlayed => right.times_played.cmp(&left.times_played),
                ChronicleSort::CapturesMade => right.captures_made.cmp(&left.captures_made),
                ChronicleSort::WinRate => compare_win_rates(left, right),
                ChronicleSort::CardId => Ordering::Equal,
            };
            order.then_with(|| left_id.cmp(right_id))
        });
        result
    }
}

fn compare_win_rates(left: &CardStatsRecord, right: &CardStatsRecord) -> Ordering {
    let left_total = u128::from(left.matches_won_with) + u128::from(left.matches_lost_with);
    let right_total = u128::from(right.matches_won_with) + u128::from(right.matches_lost_with);
    match (left_total == 0, right_total == 0) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => (u128::from(right.matches_won_with) * left_total)
            .cmp(&(u128::from(left.matches_won_with) * right_total)),
    }
}
