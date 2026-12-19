// SPDX-License-Identifier: GPL-3.0-only
//! Layered `.px v3` sprite loader with priority resolution, `Ctrl+R` hot-reload,
//! and graceful fallback so missing or corrupted disk files never crash the TUI.
//!
//! Load priority (highest overrides lowest):
//! 1. CLI `--assets-dir <DIR>`
//! 2. Environment variable `TTT_ASSETS_DIR`
//! 3. Sibling `assets_override/` (next to executable or current working directory)
//! 4. Workspace/bundled `assets/sprites/`
//! 5. Built-in Wave 1 original pilot `.px v3` sprites (`original-ttt`, zero disk I/O)

use crate::renderer::px3::{PixelGrid, PxSource, PxSprite, Rgb, parse_px3, parse_px3_tolerant};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use ttt_core::{CardCatalog, CardCategory, CardId, Element};

mod embedded_px3 {
    include!(concat!(env!("OUT_DIR"), "/embedded_px3.rs"));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpriteOrigin {
    BuiltInPilot,
    EmbeddedAsset,
    DiskAssets,
    DiskOverride,
}

impl SpriteOrigin {
    #[allow(dead_code)]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::BuiltInPilot => "built-in .px3",
            Self::EmbeddedAsset => "embedded .px3",
            Self::DiskAssets => "assets/ .px3",
            Self::DiskOverride => "override .px3",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSprite {
    pub sprite: PxSprite,
    pub origin: SpriteOrigin,
    pub source_path: Option<PathBuf>,
}

impl LoadedSprite {
    pub fn slug(&self) -> &str {
        &self.sprite.slug
    }

    #[allow(dead_code)]
    pub fn id(&self) -> Option<CardId> {
        self.sprite.id
    }

    pub fn detail(&self) -> Option<&PixelGrid> {
        self.sprite.detail()
    }

    pub fn board(&self) -> Option<&PixelGrid> {
        self.sprite.board()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReloadSummary {
    pub builtin_count: usize,
    pub disk_loaded_count: usize,
    pub override_loaded_count: usize,
    pub disk_errors: usize,
    pub total_count: usize,
    pub active_dirs: Vec<PathBuf>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SpriteRegistry {
    by_slug: BTreeMap<String, LoadedSprite>,
    original_by_slug: BTreeMap<String, LoadedSprite>,
    by_id: BTreeMap<CardId, String>,
    cli_assets_dir: Option<PathBuf>,
    allow_disk_scan: bool,
    original_art_only: bool,
    full_art_available: bool,
    last_summary: ReloadSummary,
}

#[allow(dead_code)]
impl SpriteRegistry {
    pub fn load(cli_assets_dir: Option<PathBuf>) -> Self {
        let mut reg = Self {
            by_slug: BTreeMap::new(),
            original_by_slug: BTreeMap::new(),
            by_id: BTreeMap::new(),
            cli_assets_dir,
            allow_disk_scan: true,
            original_art_only: false,
            full_art_available: false,
            last_summary: ReloadSummary::default(),
        };
        reg.reload();
        reg
    }

    /// Construct a registry strictly from built-in pilot `.px v3` sprites with zero disk reads.
    pub fn load_builtin_only() -> Self {
        let mut reg = Self {
            by_slug: BTreeMap::new(),
            original_by_slug: BTreeMap::new(),
            by_id: BTreeMap::new(),
            cli_assets_dir: None,
            allow_disk_scan: false,
            original_art_only: false,
            full_art_available: false,
            last_summary: ReloadSummary::default(),
        };
        reg.reload();
        reg
    }

    /// Reload all layers in priority order (called at startup and on `Ctrl+R`).
    pub fn reload(&mut self) -> ReloadSummary {
        let mut by_slug: BTreeMap<String, LoadedSprite> = BTreeMap::new();
        let mut original_by_slug = BTreeMap::new();
        let mut by_id: BTreeMap<CardId, String> = BTreeMap::new();
        let mut summary = ReloadSummary::default();

        // Layer 1 (lowest): built-in Wave 1 original pilot `.px v3` sprites
        for raw in build_builtin_pilot_px3_docs() {
            let parsed = parse_px3(&raw).expect("built-in pilot .px v3 sprite must be valid");
            insert_loaded(
                &mut by_slug,
                &mut by_id,
                &mut original_by_slug,
                LoadedSprite {
                    sprite: parsed,
                    origin: SpriteOrigin::BuiltInPilot,
                    source_path: None,
                },
            );
        }
        summary.builtin_count = by_slug.len();

        // Layer 2: compile-time embedded `assets/sprites/**/*.px` via build.rs
        for &(stem, raw) in embedded_px3::EMBEDDED_PX3_ASSETS {
            if let Ok(mut parsed) = parse_px3(raw).or_else(|_| parse_px3_tolerant(raw)) {
                if parsed.slug == "unnamed_sprite" {
                    parsed.slug = stem.to_string();
                }
                insert_loaded(
                    &mut by_slug,
                    &mut by_id,
                    &mut original_by_slug,
                    LoadedSprite {
                        sprite: parsed,
                        origin: SpriteOrigin::EmbeddedAsset,
                        source_path: None,
                    },
                );
            }
        }

        if self.allow_disk_scan {
            // Collect directories from lowest to highest priority so higher priority overwrites cleanly:
            //   assets/sprites -> sibling assets_override -> env TTT_ASSETS_DIR -> CLI --assets-dir
            let mut layered_dirs: Vec<(PathBuf, SpriteOrigin)> = Vec::new();

            if let Some(base) = find_workspace_assets_sprites_dir() {
                layered_dirs.push((base, SpriteOrigin::DiskAssets));
            }
            for ov in find_override_dirs() {
                layered_dirs.push((ov, SpriteOrigin::DiskOverride));
            }
            if let Ok(env_dir) = env::var("TTT_ASSETS_DIR") {
                let p = PathBuf::from(env_dir.trim());
                if !p.as_os_str().is_empty() && p.is_dir() {
                    layered_dirs.push((resolve_root_or_sprites(&p), SpriteOrigin::DiskOverride));
                }
            }
            if let Some(ref cli_dir) = self.cli_assets_dir
                && cli_dir.is_dir()
            {
                layered_dirs.push((resolve_root_or_sprites(cli_dir), SpriteOrigin::DiskOverride));
            }

            // Deduplicate consecutive identical canonical paths while preserving priority order
            let mut seen = Vec::new();
            for (dir, origin) in layered_dirs {
                let norm = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
                if seen.iter().any(|(p, o)| p == &norm && *o == origin) {
                    continue;
                }
                seen.push((norm, origin));
                summary.active_dirs.push(dir.clone());

                let files = collect_px_files(&dir, 3);
                for file in files {
                    match fs::read_to_string(&file) {
                        Ok(raw) => match parse_px3(&raw).or_else(|_| parse_px3_tolerant(&raw)) {
                            Ok(mut parsed) => {
                                if parsed.slug == "unnamed_sprite"
                                    && let Some(stem) = file.file_stem().and_then(|s| s.to_str())
                                {
                                    parsed.slug = stem.to_string();
                                }
                                insert_loaded(
                                    &mut by_slug,
                                    &mut by_id,
                                    &mut original_by_slug,
                                    LoadedSprite {
                                        sprite: parsed,
                                        origin,
                                        source_path: Some(file),
                                    },
                                );
                                match origin {
                                    SpriteOrigin::DiskAssets => summary.disk_loaded_count += 1,
                                    SpriteOrigin::DiskOverride => {
                                        summary.override_loaded_count += 1
                                    }
                                    SpriteOrigin::BuiltInPilot | SpriteOrigin::EmbeddedAsset => {}
                                }
                            }
                            Err(err) => {
                                summary.disk_errors += 1;
                                summary.last_error = Some(format!(
                                    "{}: {}",
                                    file.file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("sprite.px"),
                                    err
                                ));
                            }
                        },
                        Err(err) => {
                            summary.disk_errors += 1;
                            summary.last_error = Some(err.to_string());
                        }
                    }
                }
            }
        }

        self.full_art_available = by_slug
            .values()
            .any(|entry| entry.sprite.id.is_some() && entry.sprite.source != PxSource::OriginalTtt);
        summary.total_count = by_slug.len();
        self.by_slug = by_slug;
        self.original_by_slug = original_by_slug;
        self.by_id = by_id;
        self.last_summary = summary.clone();
        summary
    }

    pub fn last_summary(&self) -> &ReloadSummary {
        &self.last_summary
    }

    pub fn set_original_art_only(&mut self, original: bool) {
        self.original_art_only = original;
    }

    pub fn original_art_active(&self) -> bool {
        self.original_art_only || !self.full_art_available
    }

    pub fn get_by_slug(&self, slug: &str) -> Option<&LoadedSprite> {
        if self.original_art_active() {
            self.original_sprite(slug)
        } else {
            self.by_slug.get(slug)
        }
    }

    pub fn original_sprite(&self, slug: &str) -> Option<&LoadedSprite> {
        self.original_by_slug.get(slug)
    }

    pub fn get_by_id(&self, id: CardId) -> Option<&LoadedSprite> {
        if !self.original_art_active()
            && let Some(slug) = self.by_id.get(&id)
            && let Some(entry) = self.get_by_slug(slug)
        {
            return Some(entry);
        }
        self.original_sprite(fallback_slug(CardCatalog::canonical().card(id).category))
    }

    pub fn world_map(&self) -> Option<&LoadedSprite> {
        if !self.original_art_active()
            && let Some(map) = self.get_by_slug("ff8_world")
        {
            return Some(map);
        }
        self.original_sprite("world_map_original")
    }

    pub fn portrait(&self, npc_id: &str) -> Option<&LoadedSprite> {
        let slug = crate::data::portrait_slug(npc_id)?;
        self.get_by_slug(slug)
            .filter(|sprite| sprite.sprite.get_section(24, 30).is_some())
    }

    pub fn get_element_badge(&self, el: Element) -> Option<&LoadedSprite> {
        let (primary, alt) = match el {
            Element::None => return None,
            Element::Earth => ("earth", "elem_earth"),
            Element::Fire => ("fire", "elem_fire"),
            Element::Water => ("water", "elem_water"),
            Element::Poison => ("poison", "elem_poison"),
            Element::Holy => ("holy", "elem_holy"),
            Element::Thunder => ("thunder", "elem_thunder"),
            Element::Wind => ("wind", "elem_wind"),
            Element::Ice => ("ice", "elem_ice"),
        };
        self.get_by_slug(primary).or_else(|| self.get_by_slug(alt))
    }

    pub fn loaded_sprites(&self) -> Vec<&LoadedSprite> {
        let by_slug = if self.original_art_active() {
            &self.original_by_slug
        } else {
            &self.by_slug
        };
        by_slug.values().collect()
    }

    pub fn card_back(&self, id: &str) -> Option<&LoadedSprite> {
        self.get_by_slug(card_back_slug(id)).filter(|loaded| {
            loaded
                .sprite
                .get_section(32, 40)
                .is_some_and(|g| !g.is_empty())
                && loaded
                    .sprite
                    .get_section(16, 20)
                    .is_some_and(|g| !g.is_empty())
        })
    }

    pub fn card_sprites(&self) -> Vec<&LoadedSprite> {
        self.loaded_sprites()
            .into_iter()
            .filter(|s| s.sprite.id.is_some() || s.sprite.slug.starts_with("card_back"))
            .collect()
    }

    pub fn set_cli_assets_dir(&mut self, dir: Option<PathBuf>) {
        self.cli_assets_dir = dir;
    }
}

fn insert_loaded(
    by_slug: &mut BTreeMap<String, LoadedSprite>,
    by_id: &mut BTreeMap<CardId, String>,
    originals: &mut BTreeMap<String, LoadedSprite>,
    loaded: LoadedSprite,
) {
    let slug = loaded.sprite.slug.clone();
    if let Some(id) = loaded.sprite.id {
        by_id.insert(id, slug.clone());
    }
    if loaded.sprite.source == PxSource::OriginalTtt {
        originals.insert(slug.clone(), loaded.clone());
    }
    by_slug.insert(slug, loaded);
}

pub const fn fallback_slug(category: CardCategory) -> &'static str {
    match category {
        CardCategory::Monster => "fallback_monster",
        CardCategory::Boss => "fallback_boss",
        CardCategory::Gf => "fallback_gf",
        CardCategory::Character => "fallback_character",
    }
}

pub fn card_back_slug(id: &str) -> &str {
    if id == ttt_core::DEFAULT_CARD_BACK_ID {
        "card_back"
    } else {
        id
    }
}

fn resolve_root_or_sprites(base: &Path) -> PathBuf {
    let nested = base.join("sprites");
    if nested.is_dir() {
        nested
    } else {
        base.to_path_buf()
    }
}

fn find_workspace_assets_sprites_dir() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("assets").join("sprites"),
        PathBuf::from("..").join("assets").join("sprites"),
        PathBuf::from("..")
            .join("..")
            .join("assets")
            .join("sprites"),
    ];
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for ancestor in dir.ancestors().take(5) {
            candidates.push(ancestor.join("assets").join("sprites"));
        }
    }
    candidates.into_iter().find(|p| p.is_dir())
}

fn find_override_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let cwd_override = PathBuf::from("assets_override");
    if cwd_override.is_dir() {
        out.push(resolve_root_or_sprites(&cwd_override));
    }
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let exe_override = dir.join("assets_override");
        if exe_override.is_dir() {
            out.push(resolve_root_or_sprites(&exe_override));
        }
    }
    out
}

fn collect_px_files(dir: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_px_files_rec(dir, max_depth, &mut out);
    out.sort();
    out
}

fn collect_px_files_rec(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            collect_px_files_rec(&path, depth - 1, out);
        } else if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("px"))
        {
            out.push(path);
        }
    }
}

// ---------------------------------------------------------------------------
// Built-in Wave 1 Original Pilot `.px v3` Assets (`original-ttt`, GPL-3.0-only)
// Ensures Wave 1 preview stage looks sharp out-of-the-box even before disk sprites
// are generated, while leaving top-left corner safe zones open for 4-way rank overlays.
// ---------------------------------------------------------------------------

struct Canvas {
    w: usize,
    h: usize,
    cells: Vec<char>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            cells: vec!['.'; w * h],
        }
    }

    fn set(&mut self, x: isize, y: isize, ch: char) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            self.cells[(y as usize) * self.w + (x as usize)] = ch;
        }
    }

    fn fill_rect(&mut self, x0: isize, y0: isize, w: isize, h: isize, ch: char) {
        for y in y0..(y0 + h) {
            for x in x0..(x0 + w) {
                self.set(x, y, ch);
            }
        }
    }

    fn fill_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, ch: char) {
        for y in 0..self.h {
            for x in 0..self.w {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let dy = (y as f32 + 0.5 - cy) / ry;
                if dx * dx + dy * dy <= 1.0 {
                    self.cells[y * self.w + x] = ch;
                }
            }
        }
    }

    fn draw_line(&mut self, x0: isize, y0: isize, x1: isize, y1: isize, ch: char, thick: isize) {
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for i in 0..=steps {
            let x = x0 + (x1 - x0) * i / steps;
            let y = y0 + (y1 - y0) * i / steps;
            for oy in 0..thick {
                for ox in 0..thick {
                    self.set(x + ox, y + oy, ch);
                }
            }
        }
    }

    /// Add a crisp 1px dark outline around all non-transparent pixels.
    fn add_outline(&mut self, outline_ch: char) {
        let src = self.cells.clone();
        for y in 0..self.h {
            for x in 0..self.w {
                if src[y * self.w + x] != '.' {
                    continue;
                }
                let mut touches = false;
                for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx >= 0
                        && ny >= 0
                        && (nx as usize) < self.w
                        && (ny as usize) < self.h
                        && src[(ny as usize) * self.w + (nx as usize)] != '.'
                    {
                        touches = true;
                        break;
                    }
                }
                if touches {
                    self.cells[y * self.w + x] = outline_ch;
                }
            }
        }
    }

    /// Downsample 2x cleanly from `32×40` -> `16×20` preserving foreground silhouette over `.`.
    fn downsample_2x(&self) -> Canvas {
        let nw = self.w / 2;
        let nh = self.h / 2;
        let mut dst = Canvas::new(nw, nh);
        for y in 0..nh {
            for x in 0..nw {
                let samples = [
                    self.cells[(y * 2) * self.w + (x * 2)],
                    self.cells[(y * 2) * self.w + (x * 2 + 1)],
                    self.cells[(y * 2 + 1) * self.w + (x * 2)],
                    self.cells[(y * 2 + 1) * self.w + (x * 2 + 1)],
                ];
                let mut chosen = '.';
                for s in samples {
                    if s != '.' && s != 'K' {
                        chosen = s;
                        break;
                    }
                }
                if chosen == '.' && samples.contains(&'K') {
                    chosen = 'K';
                }
                dst.cells[y * nw + x] = chosen;
            }
        }
        dst
    }

    fn push_rows(&self, out: &mut String) {
        for y in 0..self.h {
            for x in 0..self.w {
                out.push(self.cells[y * self.w + x]);
            }
            out.push('\n');
        }
    }
}

fn format_px3_doc(
    id: Option<CardId>,
    slug: &str,
    palette: &[(char, &str)],
    hero: &Canvas,
    board: Option<&Canvas>,
) -> String {
    let mut doc = String::new();
    doc.push_str("# SPDX-License-Identifier: GPL-3.0-only\n");
    doc.push_str("format: px3\n");
    if let Some(cid) = id {
        doc.push_str(&format!("id: {cid}\n"));
    }
    doc.push_str(&format!("slug: {slug}\n"));
    doc.push_str(&format!("source: {}\n", PxSource::OriginalTtt.as_str()));
    doc.push_str("style: Original TTT Pilot\n");
    doc.push_str("---palette---\n");
    for (k, hex) in palette {
        doc.push_str(&format!("{k}={hex}\n"));
    }
    doc.push_str(&format!("---{}x{}---\n", hero.w, hero.h));
    hero.push_rows(&mut doc);
    if let Some(b) = board {
        doc.push_str(&format!("---{}x{}---\n", b.w, b.h));
        b.push_rows(&mut doc);
    }
    doc
}

fn build_builtin_pilot_px3_docs() -> Vec<String> {
    let mut docs = Vec::new();

    // 1. 109_squall — Gunblade & fur-collar hero silhouette (shifted slightly down-right for top-left safe zone)
    {
        let mut c = Canvas::new(32, 40);
        // Gunblade diagonal blade
        c.draw_line(24, 6, 13, 28, 'S', 2);
        c.draw_line(25, 6, 14, 28, 'W', 1);
        c.fill_rect(11, 27, 4, 4, 'G');
        // Flowing brown hair & face
        c.fill_ellipse(18.0, 14.0, 5.2, 5.0, 'H');
        c.fill_ellipse(18.0, 15.0, 3.6, 3.8, 'F');
        c.fill_rect(14, 10, 8, 3, 'H');
        c.set(16, 15, 'K');
        c.set(19, 15, 'K');
        // Iconic white fur collar + black leather jacket
        c.fill_ellipse(18.0, 21.0, 7.0, 2.6, 'W');
        c.fill_rect(12, 22, 12, 11, 'B');
        c.fill_rect(15, 22, 6, 6, 'W');
        c.fill_rect(12, 31, 12, 2, 'G');
        c.fill_rect(13, 33, 4, 5, 'D');
        c.fill_rect(19, 33, 4, 5, 'D');
        c.add_outline('K');
        let b = c.downsample_2x();
        docs.push(format_px3_doc(
            Some(109),
            "109_squall",
            &[
                ('K', "#141824"),
                ('H', "#6E4832"),
                ('F', "#F2CEB0"),
                ('W', "#F4F6FA"),
                ('S', "#B8C8DC"),
                ('B', "#2A2E3A"),
                ('D', "#3C4252"),
                ('G', "#D4B068"),
            ],
            &c,
            Some(&b),
        ));
    }

    // 2. 084_ifrit — Horned flame GF silhouette
    {
        let mut c = Canvas::new(32, 40);
        // Blazing aura
        c.fill_ellipse(17.5, 20.0, 10.0, 12.5, 'O');
        c.fill_ellipse(17.5, 19.0, 8.0, 10.0, 'Y');
        // Curved horns
        c.draw_line(11, 9, 15, 15, 'W', 2);
        c.draw_line(24, 9, 20, 15, 'W', 2);
        // Crimson torso & head
        c.fill_ellipse(17.5, 17.5, 5.0, 4.5, 'R');
        c.fill_ellipse(17.5, 26.0, 7.5, 7.0, 'R');
        c.fill_ellipse(17.5, 25.0, 5.0, 4.5, 'M');
        // Glowing yellow eyes & fangs
        c.fill_rect(15, 16, 2, 1, 'Y');
        c.fill_rect(19, 16, 2, 1, 'Y');
        c.fill_rect(16, 19, 4, 1, 'W');
        // Claws
        c.fill_rect(9, 24, 3, 5, 'M');
        c.fill_rect(23, 24, 3, 5, 'M');
        c.add_outline('K');
        let b = c.downsample_2x();
        docs.push(format_px3_doc(
            Some(84),
            "084_ifrit",
            &[
                ('K', "#1A0E12"),
                ('R', "#B82828"),
                ('M', "#821C20"),
                ('O', "#F07024"),
                ('Y', "#FFE064"),
                ('W', "#FFF4D8"),
            ],
            &c,
            Some(&b),
        ));
    }

    // 3. 107_edea — Sorceress crescent headdress & velvet robe
    {
        let mut c = Canvas::new(32, 40);
        // Golden crescent crown behind head
        c.fill_ellipse(18.0, 13.0, 9.5, 5.5, 'G');
        c.fill_ellipse(18.0, 11.5, 7.0, 4.0, '.');
        // Dark hair & pale face
        c.fill_ellipse(18.0, 15.5, 4.2, 4.4, 'P');
        c.fill_ellipse(18.0, 16.0, 3.0, 3.4, 'F');
        c.set(17, 16, 'K');
        c.set(19, 16, 'K');
        // Flowing crimson/indigo sorceress gown
        c.fill_ellipse(18.0, 29.0, 8.5, 8.5, 'V');
        c.fill_rect(15, 21, 6, 15, 'R');
        c.fill_rect(17, 21, 2, 15, 'G');
        c.add_outline('K');
        let b = c.downsample_2x();
        docs.push(format_px3_doc(
            Some(107),
            "107_edea",
            &[
                ('K', "#12101C"),
                ('G', "#E4BC64"),
                ('P', "#241E36"),
                ('F', "#F4D8CE"),
                ('V', "#3A2254"),
                ('R', "#9E243C"),
            ],
            &c,
            Some(&b),
        ));
    }

    // 4. 036_bomb — Classic floating fiery Bomb monster
    {
        let mut c = Canvas::new(32, 40);
        // Top flame crest
        c.fill_ellipse(18.0, 12.0, 5.0, 5.5, 'Y');
        c.fill_ellipse(18.0, 14.0, 6.5, 4.5, 'O');
        // Round burning body
        c.fill_ellipse(18.0, 24.0, 8.5, 8.2, 'R');
        c.fill_ellipse(17.0, 22.0, 6.0, 5.5, 'O');
        // Sinister eyes & jagged grin
        c.fill_rect(14, 21, 3, 2, 'Y');
        c.fill_rect(19, 21, 3, 2, 'Y');
        c.fill_rect(13, 26, 10, 2, 'K');
        c.set(14, 26, 'W');
        c.set(17, 26, 'W');
        c.set(20, 26, 'W');
        c.set(15, 27, 'W');
        c.set(19, 27, 'W');
        c.add_outline('K');
        let b = c.downsample_2x();
        docs.push(format_px3_doc(
            Some(36),
            "036_bomb",
            &[
                ('K', "#180C10"),
                ('R', "#C83428"),
                ('O', "#F48024"),
                ('Y', "#FFE45E"),
                ('W', "#FFF8E4"),
            ],
            &c,
            Some(&b),
        ));
    }

    // 5. 000_geezard — Lv1 scaly green lizard-monster
    {
        let mut c = Canvas::new(32, 40);
        // Curled tail & hind legs
        c.fill_ellipse(21.0, 29.0, 7.0, 6.5, 'G');
        c.fill_ellipse(16.0, 25.0, 6.0, 6.5, 'L');
        c.fill_ellipse(14.0, 17.5, 5.5, 4.0, 'L');
        // Belly & dorsal crest
        c.fill_ellipse(16.0, 27.0, 3.8, 4.2, 'Y');
        c.draw_line(19, 14, 24, 22, 'Y', 2);
        // Eye & snout
        c.fill_rect(12, 16, 2, 2, 'R');
        c.fill_rect(11, 19, 4, 1, 'W');
        c.add_outline('K');
        let b = c.downsample_2x();
        docs.push(format_px3_doc(
            Some(0),
            "000_geezard",
            &[
                ('K', "#101E14"),
                ('G', "#2E7D44"),
                ('L', "#52B862"),
                ('Y', "#DFD07A"),
                ('R', "#F04848"),
                ('W', "#F4F8F4"),
            ],
            &c,
            Some(&b),
        ));
    }

    // 6. card_back — Original Triple Triad ornate brass & silver crest
    {
        let mut c = Canvas::new(32, 40);
        c.fill_rect(2, 2, 28, 36, 'N');
        c.fill_rect(4, 4, 24, 32, 'B');
        c.fill_ellipse(16.0, 20.0, 9.0, 12.0, 'G');
        c.fill_ellipse(16.0, 20.0, 7.0, 9.5, 'N');
        // Crossed twin blades & diamond centerpiece
        c.draw_line(9, 10, 22, 29, 'S', 2);
        c.draw_line(22, 10, 9, 29, 'S', 2);
        c.fill_ellipse(16.0, 20.0, 3.2, 4.2, 'W');
        c.fill_ellipse(16.0, 20.0, 1.8, 2.2, 'G');
        c.add_outline('K');
        let b = c.downsample_2x();
        docs.push(format_px3_doc(
            None,
            "card_back",
            &[
                ('K', "#121016"),
                ('N', "#2B2230"),
                ('B', "#44364C"),
                ('G', "#CCA860"),
                ('S', "#C8D0DC"),
                ('W', "#F4F6FA"),
            ],
            &c,
            Some(&b),
        ));
    }

    // 7. Eight 8x8 original element badges
    let elem_specs: [(&str, &str, &str); 8] = [
        ("elem_fire", "#FF6828", "#FFE060"),
        ("elem_ice", "#54C8FF", "#E4FAFF"),
        ("elem_thunder", "#F8D438", "#FFF8B0"),
        ("elem_earth", "#C48A44", "#F0CE90"),
        ("elem_poison", "#B258E8", "#E8B8FF"),
        ("elem_wind", "#54D884", "#C8FFE0"),
        ("elem_water", "#3C98F8", "#B4E4FF"),
        ("elem_holy", "#F8E898", "#FFFFFF"),
    ];
    for (slug, main_hex, hi_hex) in elem_specs {
        let mut c = Canvas::new(8, 8);
        c.fill_ellipse(4.0, 4.0, 3.0, 3.0, 'M');
        c.fill_ellipse(3.6, 3.4, 1.5, 1.5, 'H');
        c.add_outline('K');
        docs.push(format_px3_doc(
            None,
            slug,
            &[('K', "#10141C"), ('M', main_hex), ('H', hi_hex)],
            &c,
            None,
        ));
    }

    docs
}

#[allow(dead_code)]
pub fn sample_rgb_palette_preview(sprite: &PxSprite, limit: usize) -> Vec<Rgb> {
    sprite.palette.values().copied().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn builtin_pilot_sprites_all_parse_strictly_with_32x40_and_16x20() {
        let reg = SpriteRegistry::load_builtin_only();
        assert!(reg.last_summary().builtin_count >= 14);
        for slug in [
            "000_geezard",
            "036_bomb",
            "084_ifrit",
            "107_edea",
            "109_squall",
            "card_back",
        ] {
            let s = reg.get_by_slug(slug).expect("pilot sprite must exist");
            assert_eq!(
                s.detail().map(|g| (g.width, g.height)),
                Some((32, 40)),
                "{slug} detail grid must be 32x40"
            );
            assert_eq!(
                s.board().map(|g| (g.width, g.height)),
                Some((16, 20)),
                "{slug} board grid must be 16x20"
            );
        }
        assert!(reg.get_by_id(109).is_some());
        assert!(reg.get_element_badge(Element::Fire).is_some());
    }

    #[test]
    fn stripped_registry_automatically_uses_original_fallbacks() {
        let mut registry = SpriteRegistry::load_builtin_only();
        registry
            .by_slug
            .retain(|_, s| s.sprite.source == PxSource::OriginalTtt);
        registry
            .by_id
            .retain(|_, slug| registry.by_slug.contains_key(slug));
        registry.full_art_available = false;
        assert!(registry.original_art_active());
        for card in CardCatalog::canonical().cards() {
            let sprite = registry.get_by_id(card.id).unwrap();
            assert_eq!(sprite.slug(), fallback_slug(card.category));
        }
        assert_eq!(registry.world_map().unwrap().slug(), "world_map_original");
    }

    #[test]
    fn cli_assets_dir_overrides_builtin_and_handles_corrupt_file_gracefully() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = env::temp_dir().join(format!("ttt_ui_sprite_loader_test_{nanos}"));
        let cards_dir = tmp.join("cards");
        fs::create_dir_all(&cards_dir).unwrap();

        let custom_px = "\
format: px3
id: 109
slug: 109_squall
source: user-local
---palette---
A=#FF00AA
---4x4---
AAAA
A..A
A..A
AAAA
";
        fs::write(cards_dir.join("109_squall.px"), custom_px).unwrap();
        // Also write a completely broken file to prove loader never panics
        fs::write(cards_dir.join("broken.px"), "not a valid px3 file").unwrap();

        let mut reg = SpriteRegistry::load(Some(tmp.clone()));
        let sum = reg.last_summary().clone();
        assert!(sum.override_loaded_count >= 1);
        assert!(sum.disk_errors >= 1);

        let squall = reg.get_by_id(109).expect("overridden squall");
        assert_eq!(squall.origin, SpriteOrigin::DiskOverride);
        assert_eq!(
            squall.detail().unwrap().get(0, 0),
            Some(Rgb(0xFF, 0x00, 0xAA))
        );

        // Hot reload after removing override reverts gracefully to DiskAssets, EmbeddedAsset, or BuiltInPilot
        let _ = fs::remove_dir_all(&tmp);
        let after = reg.reload();
        assert_eq!(after.override_loaded_count, 0);
        assert!(matches!(
            reg.get_by_id(109).unwrap().origin,
            SpriteOrigin::BuiltInPilot | SpriteOrigin::EmbeddedAsset | SpriteOrigin::DiskAssets
        ));
    }
}
