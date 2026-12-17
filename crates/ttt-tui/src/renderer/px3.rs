// SPDX-License-Identifier: GPL-3.0-only
//! `.px v3` single-file multi-resolution pixel art parser.
//!
//! Format specification (`docs/03-card-data-and-asset-policy.md`):
//! - Header keys: `format: px3`, optional `id: <u8>`, `slug: <name>`, `source: <origin>`, `style: <tag>`
//! - Shared `---palette---` section: up to 24 opaque `KEY=#RRGGBB` entries (`.` is always transparent)
//! - One or more arbitrary even-height `---WxH---` pixel grids (e.g. `---32x40---`, `---16x20---`, `---8x8---`)

use ratatui::style::Color;
use std::collections::BTreeMap;
use std::fmt;
use ttt_core::CardId;

/// Maximum opaque colors allowed in a `.px v3` `---palette---` section (excluding transparent `.`).
pub const MAX_PX3_PALETTE_COLORS: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    #[inline]
    pub const fn to_color(self) -> Color {
        Color::Rgb(self.0, self.1, self.2)
    }

    #[allow(dead_code)]
    #[inline]
    pub const fn from_tuple(t: (u8, u8, u8)) -> Self {
        Self(t.0, t.1, t.2)
    }
}

/// Asset provenance tag declared by `.px v3` `source:` header (ADR-014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PxSource {
    OriginalTtt,
    AdaptedFfrk,
    UserLocal,
    Other(String),
}

impl PxSource {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "original-ttt" | "original" => Self::OriginalTtt,
            "adapted-ffrk" | "ffrk" => Self::AdaptedFfrk,
            "user-local" | "user" => Self::UserLocal,
            other => Self::Other(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::OriginalTtt => "original-ttt",
            Self::AdaptedFfrk => "adapted-ffrk",
            Self::UserLocal => "user-local",
            Self::Other(s) => s.as_str(),
        }
    }
}

/// 2D pixel grid supporting arbitrary non-square dimensions (`32×40`, `16×20`, `8×8`, `64×36`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelGrid {
    pub width: usize,
    pub height: usize,
    /// Row-major `height * width` pixels (`None` = transparent `.`).
    pub pixels: Vec<Option<Rgb>>,
}

#[allow(dead_code)]
impl PixelGrid {
    pub fn new(width: usize, height: usize, pixels: Vec<Option<Rgb>>) -> Self {
        debug_assert_eq!(pixels.len(), width * height);
        Self {
            width,
            height,
            pixels,
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> Option<Rgb> {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x]
        } else {
            None
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0 || self.pixels.is_empty()
    }

    pub fn non_empty_count(&self) -> usize {
        self.pixels.iter().filter(|p| p.is_some()).count()
    }

    pub fn transparent_ratio(&self) -> f32 {
        if self.pixels.is_empty() {
            return 1.0;
        }
        let transparent = self.pixels.iter().filter(|p| p.is_none()).count();
        transparent as f32 / self.pixels.len() as f32
    }
}

/// Decoded single-file `.px v3` sprite containing metadata, palette, and one or more resolution grids.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct PxSprite {
    pub format: String,
    pub id: Option<CardId>,
    pub slug: String,
    pub source: PxSource,
    pub style: String,
    pub palette: BTreeMap<char, Rgb>,
    /// Keyed by `(width, height)`, e.g. `(32, 40)`, `(16, 20)`, `(8, 8)`.
    pub sections: BTreeMap<(usize, usize), PixelGrid>,
    /// Non-fatal diagnostic warnings collected during tolerant parsing.
    pub warnings: Vec<String>,
}

#[allow(dead_code)]
impl PxSprite {
    pub fn get_section(&self, width: usize, height: usize) -> Option<&PixelGrid> {
        self.sections.get(&(width, height))
    }

    /// Preferred hero/detail grid (`32×40` if present, otherwise the largest section by pixel area).
    pub fn detail(&self) -> Option<&PixelGrid> {
        self.sections.get(&(32, 40)).or_else(|| {
            self.sections
                .values()
                .max_by_key(|g| g.width.saturating_mul(g.height))
        })
    }

    /// Preferred board/mini grid (`16×20` if present, otherwise the smallest section by pixel area).
    pub fn board(&self) -> Option<&PixelGrid> {
        self.sections.get(&(16, 20)).or_else(|| {
            self.sections
                .values()
                .min_by_key(|g| g.width.saturating_mul(g.height))
        })
    }

    pub fn palette_len(&self) -> usize {
        self.palette.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Px3Error {
    pub message: String,
}

impl Px3Error {
    fn new(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
        }
    }
}

impl fmt::Display for Px3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Px3Error {}

pub fn parse_hex_rgb(raw: &str) -> Result<Rgb, Px3Error> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.is_ascii() {
        return Err(Px3Error::new(format!(
            "invalid hex color '{raw}' (expected #RRGGBB)"
        )));
    }
    let r = u8::from_str_radix(&hex[0..2], 16)
        .map_err(|_| Px3Error::new(format!("invalid hex color '{raw}'")))?;
    let g = u8::from_str_radix(&hex[2..4], 16)
        .map_err(|_| Px3Error::new(format!("invalid hex color '{raw}'")))?;
    let b = u8::from_str_radix(&hex[4..6], 16)
        .map_err(|_| Px3Error::new(format!("invalid hex color '{raw}'")))?;
    Ok(Rgb(r, g, b))
}

fn parse_dim_marker(trimmed: &str) -> Option<Result<(usize, usize), Px3Error>> {
    let inner = trimmed.strip_prefix("---")?.strip_suffix("---")?.trim();
    if inner.eq_ignore_ascii_case("palette") {
        return None;
    }
    let sep_pos = inner.find(['x', 'X'])?;
    let w_str = inner[..sep_pos].trim();
    let h_str = inner[sep_pos + 1..].trim();
    if w_str.is_empty() || h_str.is_empty() {
        return None;
    }
    let w = match w_str.parse::<usize>() {
        Ok(v) => v,
        Err(_) => {
            return Some(Err(Px3Error::new(format!(
                "invalid section width in '{trimmed}'"
            ))));
        }
    };
    let h = match h_str.parse::<usize>() {
        Ok(v) => v,
        Err(_) => {
            return Some(Err(Px3Error::new(format!(
                "invalid section height in '{trimmed}'"
            ))));
        }
    };
    if w == 0 || h < 2 {
        return Some(Err(Px3Error::new(format!(
            "section '{trimmed}' dimensions must be >= 1x2"
        ))));
    }
    if !h.is_multiple_of(2) {
        return Some(Err(Px3Error::new(format!(
            "section '{trimmed}' height {h} must be even for halfblock rendering"
        ))));
    }
    Some(Ok((w, h)))
}

/// Strictly parse a `.px v3` document (enforces `<= 24` palette colors, even heights,
/// exact row/column counts, and valid palette keys).
pub fn parse_px3(src: &str) -> Result<PxSprite, Px3Error> {
    parse_px3_internal(src, false)
}

/// Tolerantly parse a `.px v3` document (pads/truncates slightly off-size rows and treats unknown
/// glyph keys as transparent `.` with warnings so user overrides never crash the TUI).
pub fn parse_px3_tolerant(src: &str) -> Result<PxSprite, Px3Error> {
    parse_px3_internal(src, true)
}

fn parse_px3_internal(src: &str, tolerant: bool) -> Result<PxSprite, Px3Error> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Header,
        Palette,
        Grid(usize, usize),
    }

    let cleaned = src.strip_prefix('\u{feff}').unwrap_or(src);
    let mut section = Section::Header;
    let mut format = String::from("px3");
    let mut id: Option<CardId> = None;
    let mut slug = String::new();
    let mut source = PxSource::OriginalTtt;
    let mut style = String::from("16-bit Pixel");
    let mut palette: BTreeMap<char, Rgb> = BTreeMap::new();
    let mut raw_sections: BTreeMap<(usize, usize), Vec<String>> = BTreeMap::new();
    let mut warnings: Vec<String> = Vec::new();

    for (line_no, raw_line) in cleaned.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();

        if trimmed.eq_ignore_ascii_case("---palette---") {
            section = Section::Palette;
            continue;
        }
        if let Some(dim_res) = parse_dim_marker(trimmed) {
            let (w, h) = dim_res?;
            section = Section::Grid(w, h);
            raw_sections.entry((w, h)).or_default();
            continue;
        }

        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        match section {
            Section::Header => {
                if let Some((k, v)) = trimmed.split_once(':') {
                    let key = k.trim().to_ascii_lowercase();
                    let val = v.trim();
                    match key.as_str() {
                        "format" => {
                            if !tolerant && !val.eq_ignore_ascii_case("px3") {
                                return Err(Px3Error::new(format!(
                                    "unsupported format '{val}' (expected 'px3')"
                                )));
                            }
                            format = val.to_string();
                        }
                        "id" => match val.parse::<CardId>() {
                            Ok(parsed) => id = Some(parsed),
                            Err(_) if tolerant => {
                                warnings.push(format!(
                                    "line {}: ignored invalid id '{val}'",
                                    line_no + 1
                                ));
                            }
                            Err(_) => {
                                return Err(Px3Error::new(format!(
                                    "line {}: invalid card id '{val}'",
                                    line_no + 1
                                )));
                            }
                        },
                        "slug" => slug = val.to_string(),
                        "source" => source = PxSource::parse(val),
                        "style" => style = val.to_string(),
                        _ => {}
                    }
                }
            }
            Section::Palette => {
                let Some((k_raw, v_raw)) = trimmed.split_once('=') else {
                    if tolerant {
                        warnings.push(format!(
                            "line {}: skipped malformed palette line '{trimmed}'",
                            line_no + 1
                        ));
                        continue;
                    }
                    return Err(Px3Error::new(format!(
                        "line {}: invalid palette entry '{trimmed}' (expected KEY=#RRGGBB)",
                        line_no + 1
                    )));
                };
                let key_str = k_raw.trim();
                let mut chars = key_str.chars();
                let Some(ch) = chars.next() else {
                    if tolerant {
                        continue;
                    }
                    return Err(Px3Error::new(format!(
                        "line {}: empty palette key",
                        line_no + 1
                    )));
                };
                if chars.next().is_some() {
                    if tolerant {
                        warnings.push(format!(
                            "line {}: ignored multi-char palette key '{key_str}'",
                            line_no + 1
                        ));
                        continue;
                    }
                    return Err(Px3Error::new(format!(
                        "line {}: palette key '{key_str}' must be a single character",
                        line_no + 1
                    )));
                }
                if ch == '.' {
                    // '.' is always transparent
                    continue;
                }
                match parse_hex_rgb(v_raw) {
                    Ok(rgb) => {
                        if !palette.contains_key(&ch) && palette.len() >= MAX_PX3_PALETTE_COLORS {
                            if tolerant {
                                warnings.push(format!(
                                    "line {}: palette exceeds {MAX_PX3_PALETTE_COLORS} colors, ignoring '{ch}'",
                                    line_no + 1
                                ));
                                continue;
                            }
                            return Err(Px3Error::new(format!(
                                "palette exceeds maximum {MAX_PX3_PALETTE_COLORS} colors (key '{ch}')"
                            )));
                        }
                        palette.insert(ch, rgb);
                    }
                    Err(err) => {
                        if tolerant {
                            warnings.push(format!("line {}: {}", line_no + 1, err.message));
                        } else {
                            return Err(err);
                        }
                    }
                }
            }
            Section::Grid(w, h) => {
                raw_sections
                    .entry((w, h))
                    .or_default()
                    .push(trimmed.to_string());
            }
        }
    }

    if raw_sections.is_empty() {
        return Err(Px3Error::new(
            "missing pixel grid section (expected e.g. ---32x40--- or ---16x20---)",
        ));
    }

    if slug.is_empty() {
        slug = match id {
            Some(cid) => format!("card_{cid:03}"),
            None => "unnamed_sprite".to_string(),
        };
    }

    let mut sections = BTreeMap::new();
    for ((w, h), rows) in raw_sections {
        if !tolerant && rows.len() != h {
            return Err(Px3Error::new(format!(
                "section {w}x{h}: expected {h} rows, found {}",
                rows.len()
            )));
        }
        if tolerant && rows.len() != h {
            warnings.push(format!(
                "section {w}x{h}: adjusted row count from {} to {h}",
                rows.len()
            ));
        }

        let mut pixels = vec![None; w * h];
        for (r, row) in rows.iter().take(h).enumerate() {
            let chars: Vec<char> = row.chars().collect();
            if !tolerant && chars.len() != w {
                return Err(Px3Error::new(format!(
                    "section {w}x{h} row {r}: expected {w} columns, found {}",
                    chars.len()
                )));
            }
            if tolerant && chars.len() != w {
                warnings.push(format!(
                    "section {w}x{h} row {r}: adjusted column count from {} to {w}",
                    chars.len()
                ));
            }
            for (c, ch) in chars.into_iter().take(w).enumerate() {
                if ch == '.' {
                    pixels[r * w + c] = None;
                } else if let Some(&rgb) = palette.get(&ch) {
                    pixels[r * w + c] = Some(rgb);
                } else if tolerant {
                    warnings.push(format!(
                        "section {w}x{h} ({c},{r}): unknown key '{ch}' treated as transparent"
                    ));
                    pixels[r * w + c] = None;
                } else {
                    return Err(Px3Error::new(format!(
                        "section {w}x{h} row {r} col {c}: unknown palette key '{ch}'"
                    )));
                }
            }
        }
        sections.insert((w, h), PixelGrid::new(w, h, pixels));
    }

    Ok(PxSprite {
        format,
        id,
        slug,
        source,
        style,
        palette,
        sections,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_px3_with_24_colors_and_non_square_multi_sections() {
        let keys: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWX".chars().collect();
        assert_eq!(keys.len(), 24);

        let mut src = String::from(
            "# SPDX-License-Identifier: GPL-3.0-only\n\
             format: px3\n\
             id: 109\n\
             slug: 109_squall\n\
             source: adapted-ffrk\n\
             style: 16-bit Pixel\n\
             ---palette---\n",
        );
        for (i, ch) in keys.iter().enumerate() {
            src.push_str(&format!("{ch}=#{:02X}{:02X}{:02X}\n", i * 10, i * 8, 200));
        }

        // 32x40 hero section
        src.push_str("---32x40---\n");
        for row in 0..40 {
            let ch = keys[row % 24];
            if row == 0 {
                src.push_str(&".".repeat(32));
            } else {
                src.push_str(&format!("..{}..", ch.to_string().repeat(28)));
            }
            src.push('\n');
        }

        // 16x20 board section
        src.push_str("---16x20---\n");
        for row in 0..20 {
            let ch = keys[row % 24];
            src.push_str(&format!(".{}.", ch.to_string().repeat(14)));
            src.push('\n');
        }

        // 8x8 badge section
        src.push_str("---8x8---\n");
        for _ in 0..8 {
            src.push_str(".ABCDEF.\n");
        }

        let sprite = parse_px3(&src).expect("valid 24-color multi-section px3 should parse");
        assert_eq!(sprite.format, "px3");
        assert_eq!(sprite.id, Some(109));
        assert_eq!(sprite.slug, "109_squall");
        assert_eq!(sprite.source, PxSource::AdaptedFfrk);
        assert_eq!(sprite.palette_len(), 24);

        let detail = sprite.detail().expect("32x40 detail section");
        assert_eq!((detail.width, detail.height), (32, 40));
        assert_eq!(detail.get(0, 0), None);
        assert_eq!(detail.get(2, 1), Some(Rgb(10, 8, 200)));

        let board = sprite.board().expect("16x20 board section");
        assert_eq!((board.width, board.height), (16, 20));

        let badge = sprite.get_section(8, 8).expect("8x8 section");
        assert_eq!((badge.width, badge.height), (8, 8));
    }

    #[test]
    fn strict_rejects_over_24_colors_and_odd_height_while_tolerant_recovers_minor_quirks() {
        // 25 colors -> rejected in strict mode
        let mut over = String::from("format: px3\nslug: over\n---palette---\n");
        for (i, ch) in "ABCDEFGHIJKLMNOPQRSTUVWXY".chars().enumerate() {
            over.push_str(&format!("{ch}=#{:02X}1020\n", i * 8));
        }
        over.push_str("---4x4---\nABCD\nEFGH\nIJKL\nMNOP\n");
        assert!(parse_px3(&over).is_err());

        // Odd height -> rejected
        let odd = "format: px3\nslug: odd\n---palette---\nK=#112233\n---4x5---\nKKKK\nKKKK\nKKKK\nKKKK\nKKKK\n";
        assert!(parse_px3(odd).is_err());

        // Tolerant mode recovers short row and unknown key
        let quirky =
            "format: px3\nslug: quirky\n---palette---\nK=#112233\n---4x4---\nKKZ\n.K..\nKKKK\n";
        let parsed = parse_px3_tolerant(quirky).expect("tolerant parser should recover");
        assert!(!parsed.warnings.is_empty());
        let g = parsed.get_section(4, 4).unwrap();
        assert_eq!(g.get(0, 0), Some(Rgb(0x11, 0x22, 0x33)));
        assert_eq!(g.get(2, 0), None);
        assert_eq!(g.get(0, 3), None);
    }
}
