// SPDX-License-Identifier: GPL-3.0-only
//! Atomic local persistence (`storage.rs`) following QBT v2.0.1's `.tmp` + `rename`
//! and corrupt-file backup/recovery discipline.
//!
//! Stores three clean files/directories under `--data-dir` (or OS user config dir):
//! - `career.v1.json`: full `CareerProfile` progression
//! - `settings.v1.json`: theme, locale, graphics mode, rule profile, controls/keybinds
//! - `replays/*.json`: recent `ReplayRecord` JSON archives (capped at `MAX_SAVED_REPLAYS`).

use crate::input::ControlConfig;
use crate::renderer::halfblock::GraphicsMode;
use crate::theme::ThemeId;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use ttt_core::{
    CareerProfile, Locale, PuzzleProgress, ReplayRecord, RuleProfile, TutorialProgress,
    WorldCatalog,
};

pub const SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const CAREER_FILE_NAME: &str = "career.v1.json";
pub const SETTINGS_FILE_NAME: &str = "settings.v1.json";
pub const REPLAYS_DIR_NAME: &str = "replays";
pub const MAX_SAVED_REPLAYS: usize = 30;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiThreads {
    #[default]
    One,
    Two,
    Four,
    Auto,
}

impl AiThreads {
    pub fn count(self) -> usize {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Four => 4,
            Self::Auto => std::thread::available_parallelism().map_or(1, |n| n.get().min(16)),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::One => "1",
            Self::Two => "2",
            Self::Four => "4",
            Self::Auto => "Auto",
        }
    }

    pub fn step(self, forward: bool) -> Self {
        let choices = [Self::One, Self::Two, Self::Four, Self::Auto];
        choices[(self as usize + if forward { 1 } else { 3 }) % 4]
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftSave {
    pub run: Option<ttt_core::DraftRunState>,
    pub history: ttt_core::DraftHistory,
}

/// User preferences persisted in `settings.v1.json` (overridden at startup by CLI `--lang`/`--theme`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TournamentSave {
    pub run: Option<ttt_core::TournamentRunState>,
    pub history: ttt_core::TournamentHistory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedSettings {
    #[serde(default = "default_settings_schema")]
    pub schema_version: u32,
    #[serde(default)]
    pub theme: ThemeId,
    #[serde(default)]
    pub locale: Locale,
    #[serde(default)]
    pub graphics_mode: GraphicsMode,
    #[serde(default)]
    pub default_profile: RuleProfile,
    #[serde(default)]
    pub controls: ControlConfig,
    #[serde(default)]
    pub tutorial_progress: TutorialProgress,
    #[serde(default)]
    pub puzzle_progress: PuzzleProgress,
    #[serde(default)]
    pub ai_threads: AiThreads,
    #[serde(default)]
    pub draft: DraftSave,
    #[serde(default)]
    pub tournament: TournamentSave,
    #[serde(default)]
    pub chronicle: ttt_core::CardChronicle,
    #[serde(default)]
    pub original_art_only: bool,
}

const fn default_settings_schema() -> u32 {
    SETTINGS_SCHEMA_VERSION
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            theme: ThemeId::default(),
            locale: Locale::default(),
            graphics_mode: GraphicsMode::Halfblock,
            default_profile: RuleProfile::Ps1Canonical,
            controls: ControlConfig::default(),
            tutorial_progress: TutorialProgress::default(),
            puzzle_progress: PuzzleProgress::default(),
            ai_threads: AiThreads::default(),
            draft: DraftSave::default(),
            tournament: TournamentSave::default(),
            chronicle: ttt_core::CardChronicle::default(),
            original_art_only: false,
        }
    }
}

/// Envelope for replay JSON files under `replays/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedReplayEnvelope {
    pub timestamp_secs: u64,
    pub label: String,
    pub record: ReplayRecord,
}

/// Loaded replay entry displayed in the Replay Viewer list (newest first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedReplayEntry {
    pub filename: String,
    pub timestamp_secs: u64,
    pub label: String,
    pub record: ReplayRecord,
}

/// Outcome of loading a JSON file with automatic corrupt-file backup & recovery.
#[derive(Debug, Clone)]
pub struct LoadOutcome<T> {
    pub value: T,
    #[allow(dead_code)]
    pub existed_on_disk: bool,
    pub recovered_from_corruption: Option<PathBuf>,
}

/// Local save store supporting atomic `.tmp` + `rename` writes and headless in-memory mode.
#[derive(Debug, Clone)]
pub struct Storage {
    root_dir: Option<PathBuf>,
    replay_seq: u32,
    in_memory_replays: Vec<SavedReplayEntry>,
}

impl Storage {
    /// Open disk-backed storage at `data_dir_override` or OS default user data directory.
    pub fn open(data_dir_override: Option<PathBuf>) -> Self {
        let root = data_dir_override.or_else(default_data_dir);
        Self {
            root_dir: root,
            replay_seq: 0,
            in_memory_replays: Vec::new(),
        }
    }

    /// Construct a no-I/O in-memory storage handle (ideal for deterministic unit tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            root_dir: None,
            replay_seq: 0,
            in_memory_replays: Vec::new(),
        }
    }

    pub fn root_dir(&self) -> Option<&Path> {
        self.root_dir.as_deref()
    }

    pub fn career_path(&self) -> Option<PathBuf> {
        self.root_dir.as_ref().map(|d| d.join(CAREER_FILE_NAME))
    }

    pub fn settings_path(&self) -> Option<PathBuf> {
        self.root_dir.as_ref().map(|d| d.join(SETTINGS_FILE_NAME))
    }

    pub fn replays_dir(&self) -> Option<PathBuf> {
        self.root_dir.as_ref().map(|d| d.join(REPLAYS_DIR_NAME))
    }

    pub fn has_career_save(&self) -> bool {
        self.career_path().is_some_and(|p| p.is_file())
    }

    /// Load `settings.v1.json`; backs up corrupt JSON and returns defaults on error.
    pub fn load_settings(&self) -> LoadOutcome<PersistedSettings> {
        let Some(path) = self.settings_path() else {
            return LoadOutcome {
                value: PersistedSettings::default(),
                existed_on_disk: false,
                recovered_from_corruption: None,
            };
        };
        if !path.is_file() {
            return LoadOutcome {
                value: PersistedSettings::default(),
                existed_on_disk: false,
                recovered_from_corruption: None,
            };
        }
        match fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedSettings>(&raw).ok())
        {
            Some(mut settings) => {
                settings.controls.ensure_complete();
                LoadOutcome {
                    value: settings,
                    existed_on_disk: true,
                    recovered_from_corruption: None,
                }
            }
            None => {
                let bak = backup_corrupt_file(&path);
                LoadOutcome {
                    value: PersistedSettings::default(),
                    existed_on_disk: false,
                    recovered_from_corruption: bak,
                }
            }
        }
    }

    /// Atomically persist `settings.v1.json`.
    pub fn save_settings(&self, settings: &PersistedSettings) -> Result<(), String> {
        let Some(path) = self.settings_path() else {
            return Ok(());
        };
        let json = serde_json::to_string_pretty(settings)
            .map_err(|e| format!("serialize settings: {e}"))?;
        write_atomic(&path, json.as_bytes())
    }

    /// Load `career.v1.json`; backs up corrupt JSON and returns a fresh `CareerProfile` on error.
    pub fn load_career(&self, world: &WorldCatalog) -> LoadOutcome<CareerProfile> {
        let Some(path) = self.career_path() else {
            return LoadOutcome {
                value: CareerProfile::new("Squall", world),
                existed_on_disk: false,
                recovered_from_corruption: None,
            };
        };
        if !path.is_file() {
            return LoadOutcome {
                value: CareerProfile::new("Squall", world),
                existed_on_disk: false,
                recovered_from_corruption: None,
            };
        }
        match fs::read_to_string(&path)
            .ok()
            .and_then(|raw| CareerProfile::from_json_str(&raw).ok())
        {
            Some(profile) => LoadOutcome {
                value: profile,
                existed_on_disk: true,
                recovered_from_corruption: None,
            },
            None => {
                let bak = backup_corrupt_file(&path);
                LoadOutcome {
                    value: CareerProfile::new("Squall", world),
                    existed_on_disk: false,
                    recovered_from_corruption: bak,
                }
            }
        }
    }

    /// Atomically persist `career.v1.json`.
    pub fn save_career(&self, profile: &CareerProfile) -> Result<(), String> {
        let Some(path) = self.career_path() else {
            return Ok(());
        };
        let json =
            serde_json::to_string_pretty(profile).map_err(|e| format!("serialize career: {e}"))?;
        write_atomic(&path, json.as_bytes())
    }

    /// Atomically save a match `ReplayRecord` under `replays/` and prune beyond `MAX_SAVED_REPLAYS`.
    pub fn save_replay(
        &mut self,
        label: impl Into<String>,
        record: ReplayRecord,
    ) -> Result<(), String> {
        self.replay_seq = self.replay_seq.wrapping_add(1);
        let ts = now_unix_secs();
        let label_str = label.into();
        let filename = format!("replay_{ts:012}_{:04}.json", self.replay_seq);

        let Some(dir) = self.replays_dir() else {
            self.in_memory_replays.insert(
                0,
                SavedReplayEntry {
                    filename,
                    timestamp_secs: ts,
                    label: label_str,
                    record,
                },
            );
            if self.in_memory_replays.len() > MAX_SAVED_REPLAYS {
                self.in_memory_replays.truncate(MAX_SAVED_REPLAYS);
            }
            return Ok(());
        };
        fs::create_dir_all(&dir).map_err(|e| format!("create replays dir: {e}"))?;
        let path = dir.join(filename);
        let env = SavedReplayEnvelope {
            timestamp_secs: ts,
            label: label_str,
            record,
        };
        let json =
            serde_json::to_string_pretty(&env).map_err(|e| format!("serialize replay: {e}"))?;
        write_atomic(&path, json.as_bytes())?;
        prune_old_replays(&dir, MAX_SAVED_REPLAYS);
        Ok(())
    }

    /// Load all valid saved replays sorted newest-first (`(timestamp_secs, filename)` descending).
    pub fn list_replays(&self) -> Vec<SavedReplayEntry> {
        let Some(dir) = self.replays_dir() else {
            return self.in_memory_replays.clone();
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_file()
                || !path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let filename = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("replay.json")
                .to_string();
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            if let Ok(env) = serde_json::from_str::<SavedReplayEnvelope>(&raw) {
                out.push(SavedReplayEntry {
                    filename,
                    timestamp_secs: env.timestamp_secs,
                    label: env.label,
                    record: env.record,
                });
            }
        }
        out.sort_by(|a, b| {
            b.timestamp_secs
                .cmp(&a.timestamp_secs)
                .then_with(|| b.filename.cmp(&a.filename))
        });
        out
    }

    /// Count saved replay JSON files currently present in `replays/`.
    pub fn replay_count(&self) -> usize {
        let Some(dir) = self.replays_dir() else {
            return self.in_memory_replays.len();
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            return 0;
        };
        entries
            .filter_map(Result::ok)
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            })
            .count()
    }
}

fn default_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(appdata) = env::var_os("APPDATA") {
            return Some(PathBuf::from(appdata).join("FF8TripleTriadTUI"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg).join("ff8-triple-triad-tui"));
        }
        if let Some(home) = env::var_os("HOME") {
            return Some(
                PathBuf::from(home)
                    .join(".config")
                    .join("ff8-triple-triad-tui"),
            );
        }
    }
    env::current_dir().ok().map(|d| d.join(".ttt_data"))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write bytes via sibling `.tmp` file + `sync_all()` + atomic `rename`.
fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    let tmp_name = format!(
        "{}.tmp",
        dest.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("ttt_save")
    );
    let tmp_path = dest.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp_path)
            .map_err(|e| format!("create temp file {}: {e}", tmp_path.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("write temp file {}: {e}", tmp_path.display()))?;
        let _ = f.sync_all();
    }

    match fs::rename(&tmp_path, dest) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            // On Windows, `rename` over an existing file can return PermissionDenied/AlreadyExists.
            // Because `tmp_path` is already safely flushed, remove dest and finish rename.
            if dest.exists() {
                let _ = fs::remove_file(dest);
                if fs::rename(&tmp_path, dest).is_ok() {
                    return Ok(());
                }
            }
            let _ = fs::remove_file(&tmp_path);
            Err(format!("atomic rename to {}: {first_err}", dest.display()))
        }
    }
}

fn backup_corrupt_file(path: &Path) -> Option<PathBuf> {
    let ts = now_unix_secs();
    let stem = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("save.json");
    let bak = path.with_file_name(format!("{stem}.corrupt.{ts}.bak"));
    fs::rename(path, &bak).ok().map(|()| bak)
}

fn prune_old_replays(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort();
    let remove_count = files.len() - keep;
    for old in files.into_iter().take(remove_count) {
        let _ = fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttt_core::{MatchConfig, MatchState};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("ttt_storage_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_save_and_reload_for_career_settings_and_replays() {
        let dir = make_temp_dir("roundtrip");
        let mut storage = Storage::open(Some(dir.clone()));
        let world = WorldCatalog::canonical();

        let mut profile = CareerProfile::new("Squall", world);
        profile.wins = 7;
        profile.seed_rank = 3;
        storage.save_career(&profile).unwrap();
        assert!(storage.has_career_save());

        let loaded = storage.load_career(world);
        assert!(loaded.existed_on_disk);
        assert!(loaded.recovered_from_corruption.is_none());
        assert_eq!(loaded.value.wins, 7);
        assert_eq!(loaded.value.seed_rank, 3);

        let settings = PersistedSettings {
            theme: ThemeId::DelingNight,
            locale: Locale::Ja,
            graphics_mode: GraphicsMode::TextOnly,
            default_profile: RuleProfile::ModernStrict,
            ..PersistedSettings::default()
        };
        storage.save_settings(&settings).unwrap();
        let loaded_set = storage.load_settings();
        assert!(loaded_set.existed_on_disk);
        assert_eq!(loaded_set.value.theme, ThemeId::DelingNight);
        assert_eq!(loaded_set.value.locale, Locale::Ja);

        let ms = MatchState::new(MatchConfig::default(), [0, 1, 2, 3, 4], [5, 6, 7, 8, 9]).unwrap();
        storage
            .save_replay("Balamb Test", ms.export_replay(None))
            .unwrap();
        assert_eq!(storage.replay_count(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_settings_with_audio_fields_load_cleanly() {
        let dir = make_temp_dir("legacy_settings_audio");
        let settings = PersistedSettings {
            theme: ThemeId::BalambGarden,
            locale: Locale::Ja,
            original_art_only: true,
            ..PersistedSettings::default()
        };
        let mut legacy = serde_json::to_value(&settings).unwrap();
        legacy["audio_enabled"] = serde_json::json!(true);
        legacy["audio_volume"] = serde_json::json!(80);
        fs::write(dir.join(SETTINGS_FILE_NAME), legacy.to_string()).unwrap();

        let storage = Storage::open(Some(dir.clone()));
        let loaded = storage.load_settings();
        assert!(loaded.existed_on_disk);
        assert!(loaded.recovered_from_corruption.is_none());
        assert_eq!(
            serde_json::to_value(&loaded.value).unwrap(),
            serde_json::to_value(&settings).unwrap()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_career_and_settings_files_are_backed_up_and_gracefully_recovered() {
        let dir = make_temp_dir("corrupt");
        fs::write(dir.join(CAREER_FILE_NAME), "{broken json!!!").unwrap();
        fs::write(dir.join(SETTINGS_FILE_NAME), "not json at all").unwrap();

        let storage = Storage::open(Some(dir.clone()));
        let world = WorldCatalog::canonical();

        let career = storage.load_career(world);
        assert!(!career.existed_on_disk);
        let bak_c = career
            .recovered_from_corruption
            .expect("corrupt career should be backed up");
        assert!(bak_c.is_file());
        assert_eq!(career.value.seed_rank, 1);

        let settings = storage.load_settings();
        assert!(!settings.existed_on_disk);
        let bak_s = settings
            .recovered_from_corruption
            .expect("corrupt settings should be backed up");
        assert!(bak_s.is_file());
        assert_eq!(settings.value.theme, ThemeId::FF8Classic);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_settings_without_tutorial_or_puzzle_fields_loads_cleanly_and_lists_replays_newest_first()
     {
        let dir = make_temp_dir("wave4_compat");
        let legacy_json = r#"{
            "schema_version": 1,
            "theme": "balamb-garden",
            "locale": "en",
            "graphics_mode": "halfblock",
            "default_profile": "ps1_canonical"
        }"#;
        fs::write(dir.join(SETTINGS_FILE_NAME), legacy_json).unwrap();

        let mut storage = Storage::open(Some(dir.clone()));
        let loaded = storage.load_settings();
        assert!(loaded.existed_on_disk);
        assert!(loaded.recovered_from_corruption.is_none());
        assert_eq!(loaded.value.theme, ThemeId::BalambGarden);
        assert_eq!(loaded.value.tutorial_progress.completed_count(), 0);
        assert_eq!(loaded.value.puzzle_progress.solved_count(), 0);

        // Persist tutorial & puzzle progress and reload
        let mut updated = loaded.value;
        updated.tutorial_progress.mark_completed(0);
        updated.puzzle_progress.record_solve("p01_basic_capture", 1);
        storage.save_settings(&updated).unwrap();
        let reloaded = storage.load_settings();
        assert!(reloaded.value.tutorial_progress.is_lesson_completed(0));
        assert!(
            reloaded
                .value
                .puzzle_progress
                .is_solved("p01_basic_capture")
        );

        // Save 2 replays + 1 corrupt replay file; list_replays must skip corrupt and sort newest-first
        let ms = MatchState::new(MatchConfig::default(), [0, 1, 2, 3, 4], [5, 6, 7, 8, 9]).unwrap();
        storage
            .save_replay("First Match", ms.export_replay(None))
            .unwrap();
        storage
            .save_replay("Second Match", ms.export_replay(None))
            .unwrap();
        fs::write(dir.join(REPLAYS_DIR_NAME).join("corrupt.json"), "{bad").unwrap();

        let listed = storage.list_replays();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].label, "Second Match");
        assert_eq!(listed[1].label, "First Match");

        let _ = fs::remove_dir_all(&dir);
    }
}
