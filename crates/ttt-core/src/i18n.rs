// SPDX-License-Identifier: GPL-3.0-only
//! Four-language locale support (`zh-Hans`, `zh-Hant`, `en`, `ja`).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::CardId;

const CANONICAL_I18N_JSON: &str = include_str!("../../../assets/i18n/i18n.v1.json");
static CANONICAL_I18N: OnceLock<I18nTable> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Locale {
    #[default]
    ZhHans,
    ZhHant,
    En,
    Ja,
}

impl Locale {
    pub const ALL: [Self; 4] = [Self::ZhHans, Self::ZhHant, Self::En, Self::Ja];

    pub const fn next(self) -> Self {
        match self {
            Self::ZhHans => Self::ZhHant,
            Self::ZhHant => Self::En,
            Self::En => Self::Ja,
            Self::Ja => Self::ZhHans,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhHans => "zh-CN",
            Self::ZhHant => "zh-TW",
            Self::En => "en",
            Self::Ja => "ja",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ZhHans => "简体中文",
            Self::ZhHant => "繁體中文",
            Self::En => "English",
            Self::Ja => "日本語",
        }
    }

    pub fn from_cli(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "zh" | "zh-cn" | "zh-hans" | "cn" => Some(Self::ZhHans),
            "zh-tw" | "zh-hant" | "tw" | "hk" => Some(Self::ZhHant),
            "en" | "en-us" | "en-gb" => Some(Self::En),
            "ja" | "jp" | "ja-jp" => Some(Self::Ja),
            _ => None,
        }
    }
}

/// Pick one of four localized strings by `Locale`.
#[inline]
pub const fn pick4<'a>(
    locale: Locale,
    zh_hans: &'a str,
    zh_hant: &'a str,
    en: &'a str,
    ja: &'a str,
) -> &'a str {
    match locale {
        Locale::ZhHans => zh_hans,
        Locale::ZhHant => zh_hant,
        Locale::En => en,
        Locale::Ja => ja,
    }
}

/// Four-language text entry matching `assets/i18n/i18n.v1.json` (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedEntry {
    #[serde(rename = "zh-Hans")]
    pub zh_hans: String,
    #[serde(rename = "zh-Hant")]
    pub zh_hant: String,
    pub en: String,
    pub ja: String,
}

impl LocalizedEntry {
    #[inline]
    pub fn get(&self, locale: Locale) -> &str {
        pick4(locale, &self.zh_hans, &self.zh_hant, &self.en, &self.ja)
    }

    #[inline]
    pub fn all_non_empty(&self) -> bool {
        !self.zh_hans.trim().is_empty()
            && !self.zh_hant.trim().is_empty()
            && !self.en.trim().is_empty()
            && !self.ja.trim().is_empty()
    }
}

/// Errors returned while parsing or validating `I18nTable`.
#[derive(Debug, Error)]
pub enum I18nError {
    #[error("failed to parse i18n JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported i18n schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
    #[error("missing required card localization for card id {0}")]
    MissingCard(CardId),
    #[error("missing required localization key '{key}' in section '{section}'")]
    MissingKey {
        section: &'static str,
        key: &'static str,
    },
    #[error("empty localized string in section '{section}' for key '{key}'")]
    EmptyTranslation { section: &'static str, key: String },
}

/// Four-language localization table loaded from `assets/i18n/i18n.v1.json` (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct I18nTable {
    pub schema_version: u32,
    pub locales: Vec<String>,
    pub cards: BTreeMap<CardId, LocalizedEntry>,
    pub regions: BTreeMap<String, LocalizedEntry>,
    pub sublocations: BTreeMap<String, LocalizedEntry>,
    pub npcs: BTreeMap<String, LocalizedEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub npc_notes: BTreeMap<String, LocalizedEntry>,
    pub rules: BTreeMap<String, LocalizedEntry>,
    pub ui: BTreeMap<String, LocalizedEntry>,
}

impl I18nTable {
    /// Return the embedded canonical four-language table parsed and validated once
    /// from `assets/i18n/i18n.v1.json` (zero file I/O).
    pub fn canonical() -> &'static Self {
        CANONICAL_I18N.get_or_init(|| {
            Self::from_json_str(CANONICAL_I18N_JSON)
                .expect("embedded assets/i18n/i18n.v1.json must satisfy Contract 6")
        })
    }

    /// Parse and validate an `i18n.v1.json` document from a JSON string.
    pub fn from_json_str(json: &str) -> Result<Self, I18nError> {
        let table: Self = serde_json::from_str(json)?;
        table.validate()?;
        Ok(table)
    }

    /// Validate Contract 6 completeness and non-empty four-language text.
    pub fn validate(&self) -> Result<(), I18nError> {
        if self.schema_version != 1 {
            return Err(I18nError::UnsupportedSchemaVersion(self.schema_version));
        }

        for id in 0..110u8 {
            let entry = self.cards.get(&id).ok_or(I18nError::MissingCard(id))?;
            if !entry.all_non_empty() {
                return Err(I18nError::EmptyTranslation {
                    section: "cards",
                    key: id.to_string(),
                });
            }
        }

        const REQUIRED_REGIONS: [&str; 8] = [
            "balamb", "galbadia", "dollet", "fh", "trabia", "centra", "esthar", "lunar",
        ];
        for key in REQUIRED_REGIONS {
            if !self.regions.contains_key(key) {
                return Err(I18nError::MissingKey {
                    section: "regions",
                    key,
                });
            }
        }

        const REQUIRED_RULES: [&str; 12] = [
            "open",
            "same",
            "plus",
            "random",
            "sudden_death",
            "same_wall",
            "elemental",
            "none",
            "one",
            "diff",
            "direct",
            "all",
        ];
        for key in REQUIRED_RULES {
            if !self.rules.contains_key(key) {
                return Err(I18nError::MissingKey {
                    section: "rules",
                    key,
                });
            }
        }

        for (section, map) in [
            ("regions", &self.regions),
            ("sublocations", &self.sublocations),
            ("npcs", &self.npcs),
            ("npc_notes", &self.npc_notes),
            ("rules", &self.rules),
            ("ui", &self.ui),
        ] {
            for (k, entry) in map {
                if !entry.all_non_empty() {
                    return Err(I18nError::EmptyTranslation {
                        section,
                        key: k.clone(),
                    });
                }
            }
        }

        Ok(())
    }

    /// Lookup localized card name (never panics; falls back to `"Unknown Card"`).
    #[inline]
    pub fn card_name(&self, id: CardId, locale: Locale) -> &str {
        self.cards
            .get(&id)
            .map(|e| e.get(locale))
            .unwrap_or("Unknown Card")
    }

    /// Lookup localized card name returning `None` if missing.
    #[inline]
    pub fn try_card_name(&self, id: CardId, locale: Locale) -> Option<&str> {
        self.cards.get(&id).map(|e| e.get(locale))
    }

    /// Lookup localized region name (never panics; falls back to `id`).
    #[inline]
    pub fn region_name<'a>(&'a self, id: &'a str, locale: Locale) -> &'a str {
        self.regions.get(id).map(|e| e.get(locale)).unwrap_or(id)
    }

    /// Lookup localized sublocation name (never panics; falls back to `id`).
    #[inline]
    pub fn sublocation_name<'a>(&'a self, id: &'a str, locale: Locale) -> &'a str {
        self.sublocations
            .get(id)
            .map(|e| e.get(locale))
            .unwrap_or(id)
    }

    /// Lookup localized NPC name (never panics; falls back to `id`).
    #[inline]
    pub fn npc_name<'a>(&'a self, id: &'a str, locale: Locale) -> &'a str {
        self.npcs.get(id).map(|e| e.get(locale)).unwrap_or(id)
    }

    /// Lookup a localized NPC note, returning `None` if no note is available.
    #[inline]
    pub fn npc_note(&self, id: &str, locale: Locale) -> Option<&str> {
        self.npc_notes.get(id).map(|entry| entry.get(locale))
    }

    /// Lookup localized rule or trade-rule name (never panics; falls back to `key`).
    #[inline]
    pub fn rule_name<'a>(&'a self, key: &'a str, locale: Locale) -> &'a str {
        self.rules.get(key).map(|e| e.get(locale)).unwrap_or(key)
    }

    /// Lookup localized UI string (never panics; falls back to `key`).
    #[inline]
    pub fn ui_text<'a>(&'a self, key: &'a str, locale: Locale) -> &'a str {
        self.ui.get(key).map(|e| e.get(locale)).unwrap_or(key)
    }
}
