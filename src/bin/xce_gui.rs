#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout,
    Margin, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use rfd::FileDialog;

use xce::codec_zstd::{default_threads, Mode};
use xce::constants::DEFAULT_EXT;
use xce::format::ArchiveIndex;
use xce::{
    assoc, is_stream_archive, list_archive, pack_paths_budgeted, repair_and_verify, unpack_archive,
    unpack_stream, verify_archive,
};

#[derive(Clone, Copy)]
struct FluentPalette {
    is_dark: bool,
    mica_base: Color32,
    card_bg: Color32,
    card_hover: Color32,
    card_stroke: Color32,
    nav_selected: Color32,
    subtle_bg: Color32,
    accent: Color32,
    accent_text: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    ok_fg: Color32,
    ok_bg: Color32,
    err_fg: Color32,
    err_bg: Color32,
    toggle_off_bg: Color32,
}

impl FluentPalette {
    fn dark() -> Self {
        Self {
            is_dark: true,
            mica_base: Color32::from_rgb(32, 32, 32),      // #202020
            card_bg: Color32::from_rgb(43, 43, 43),        // #2B2B2B
            card_hover: Color32::from_rgb(53, 53, 53),     // #353535
            card_stroke: Color32::from_rgb(58, 58, 58),    // #3A3A3A
            nav_selected: Color32::from_rgb(45, 45, 45),   // #2D2D2D
            subtle_bg: Color32::from_rgb(36, 36, 36),      // #242424
            accent: Color32::from_rgb(96, 205, 255),       // #60CDFF (Win11 Dark Accent)
            accent_text: Color32::from_rgb(0, 0, 0),
            text_primary: Color32::from_rgb(255, 255, 255),
            text_secondary: Color32::from_rgb(176, 176, 176),
            ok_fg: Color32::from_rgb(108, 203, 95),        // Win11 SystemFillColorSuccess
            ok_bg: Color32::from_rgb(33, 50, 32),
            err_fg: Color32::from_rgb(255, 153, 164),      // Win11 SystemFillColorCritical
            err_bg: Color32::from_rgb(66, 39, 43),
            toggle_off_bg: Color32::from_rgb(90, 90, 90),
        }
    }

    fn light() -> Self {
        Self {
            is_dark: false,
            mica_base: Color32::from_rgb(243, 243, 243),   // #F3F3F3
            card_bg: Color32::from_rgb(255, 255, 255),     // #FFFFFF
            card_hover: Color32::from_rgb(249, 249, 249),  // #F9F9F9
            card_stroke: Color32::from_rgb(229, 229, 229), // #E5E5E5
            nav_selected: Color32::from_rgb(234, 234, 234),// #EAEAEA
            subtle_bg: Color32::from_rgb(246, 246, 246),
            accent: Color32::from_rgb(0, 103, 192),        // #0067C0 (Win11 Light Accent)
            accent_text: Color32::from_rgb(255, 255, 255),
            text_primary: Color32::from_rgb(27, 27, 27),
            text_secondary: Color32::from_rgb(95, 95, 95),
            ok_fg: Color32::from_rgb(15, 123, 15),
            ok_bg: Color32::from_rgb(223, 246, 221),
            err_fg: Color32::from_rgb(196, 43, 28),
            err_bg: Color32::from_rgb(253, 231, 233),
            toggle_off_bg: Color32::from_rgb(140, 140, 140),
        }
    }
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    // Windows 11 原生 Segoe UI + Microsoft JhengHei（繁中路徑不變豆腐方塊）
    let mut loaded_primary = false;
    #[cfg(target_os = "windows")]
    {
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
            fonts
                .font_data
                .insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "segoe_ui".to_owned());
            loaded_primary = true;
        }
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\msjh.ttc") {
            fonts
                .font_data
                .insert("msjh".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push("msjh".to_owned());
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
            fonts
                .font_data
                .insert("sf_ns".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "sf_ns".to_owned());
            loaded_primary = true;
        }
    }

    let _ = loaded_primary;
    ctx.set_fonts(fonts);
}

fn apply_fluent_theme(ctx: &egui::Context, p: FluentPalette) {
    let mut v = if p.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = p.mica_base;
    v.window_fill = p.card_bg;
    v.extreme_bg_color = p.subtle_bg;
    v.override_text_color = Some(p.text_primary);

    // Win11 Control CornerRadius = 4px (cards = 8px)
    v.widgets.noninteractive.corner_radius = CornerRadius::same(4);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.card_stroke);

    v.widgets.inactive.bg_fill = p.card_bg;
    v.widgets.inactive.weak_bg_fill = p.card_bg;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.card_stroke);
    v.widgets.inactive.corner_radius = CornerRadius::same(5);

    v.widgets.hovered.bg_fill = p.card_hover;
    v.widgets.hovered.weak_bg_fill = p.card_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.card_stroke);
    v.widgets.hovered.corner_radius = CornerRadius::same(5);

    v.widgets.active.bg_fill = p.nav_selected;
    v.widgets.active.weak_bg_fill = p.nav_selected;
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.corner_radius = CornerRadius::same(5);

    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.popup_shadow = egui::epaint::Shadow::NONE;
    v.window_shadow = egui::epaint::Shadow::NONE;
    ctx.set_visuals(v);
}

fn win11_card(p: FluentPalette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(16, 12))
}

fn accent_button(ui: &mut egui::Ui, p: FluentPalette, enabled: bool, label: &str, width: f32) -> bool {
    let bg = if enabled { p.accent } else { p.card_stroke };
    let fg = if enabled { p.accent_text } else { p.text_secondary };
    let btn = egui::Button::new(RichText::new(label).size(13.5).color(fg))
        .fill(bg)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(5))
        .min_size(Vec2::new(width, 34.0));
    ui.add_enabled(enabled, btn).clicked()
}

fn secondary_button(ui: &mut egui::Ui, p: FluentPalette, enabled: bool, label: &str) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(13.0).color(p.text_primary))
        .fill(if p.is_dark {
            Color32::from_rgb(56, 56, 56)
        } else {
            Color32::from_rgb(251, 251, 251)
        })
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(5))
        .min_size(Vec2::new(0.0, 30.0));
    ui.add_enabled(enabled, btn).clicked()
}

/// 手繪 Windows 11 原生風格 Pill Toggle Switch。
fn fluent_toggle(ui: &mut egui::Ui, p: FluentPalette, on: &mut bool, enabled: bool) -> egui::Response {
    let desired = Vec2::new(40.0, 20.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut resp) = ui.allocate_exact_size(desired, sense);
    if resp.clicked() && enabled {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(resp.id, *on);
        let radius = rect.height() * 0.5;
        let bg = if *on { p.accent } else { Color32::TRANSPARENT };
        let stroke = if *on {
            Stroke::NONE
        } else {
            Stroke::new(1.2, p.toggle_off_bg)
        };
        ui.painter()
            .rect(rect, CornerRadius::same(radius as u8), bg, stroke, StrokeKind::Inside);
        let circle_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        let knob_r = if resp.hovered() && enabled { 6.5 } else { 5.5 };
        let knob_color = if *on { p.accent_text } else { p.text_secondary };
        ui.painter()
            .circle_filled(egui::pos2(circle_x, rect.center().y), knob_r, knob_color);
    }
    resp
}

/// Windows 11 Settings 風格的側邊導覽按鈕（含左側藍色圓角指示條）。
fn nav_item(ui: &mut egui::Ui, p: FluentPalette, selected: bool, enabled: bool, glyph: &str, label: &str) -> bool {
    let desired = Vec2::new(ui.available_width(), 36.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let bg = if selected {
            p.nav_selected
        } else if resp.hovered() && enabled {
            p.card_hover
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), bg);
        }
        // Win11 signature 3px × 16px rounded accent indicator bar
        if selected {
            let pill = Rect::from_center_size(
                egui::pos2(rect.left() + 3.0, rect.center().y),
                Vec2::new(3.0, 16.0),
            );
            ui.painter()
                .rect_filled(pill, CornerRadius::same(2), p.accent);
        }
        let text_color = if selected || (resp.hovered() && enabled) {
            p.text_primary
        } else {
            p.text_secondary
        };
        ui.painter().text(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            glyph,
            FontId::proportional(13.5),
            text_color,
        );
        ui.painter().text(
            egui::pos2(rect.left() + 36.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.5),
            text_color,
        );
    }

    resp.clicked() && enabled
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Pack,
    Unpack,
    Inspect,
    Repair,
    Settings,
}

enum WorkerEvent {
    PackDone(Result<PackResultView, String>),
    UnpackDone(Result<String, String>),
    VerifyDone(Result<String, String>),
    RepairDone(Result<String, String>),
}

struct PackResultView {
    out_path: PathBuf,
    files: usize,
    raw_bytes: u64,
    archive_bytes: u64,
    comp_bytes: u64,
    dedup_chunks: usize,
    dedup_saved: u64,
    solid_blocks: usize,
    solid_files: usize,
    recovery_pct: u8,
    elapsed: f64,
    mode_label: String,
    codecs: String,
}

struct XceGuiApp {
    tab: Tab,
    dark_mode: bool,
    pack_inputs: Vec<PathBuf>,
    pack_output: Option<PathBuf>,
    pack_mode: Mode,
    pack_dedup: bool,
    pack_solid: bool,
    pack_recovery: u8,
    pack_time_budget: u64,
    pack_result: Option<PackResultView>,
    unpack_archive: Option<PathBuf>,
    unpack_dir: Option<PathBuf>,
    inspect_archive: Option<PathBuf>,
    inspect_index: Option<ArchiveIndex>,
    repair_input: Option<PathBuf>,
    repair_output: Option<PathBuf>,
    assoc_status: assoc::AssocStatus,
    assoc_context_menu: bool,
    assoc_add_path: bool,
    busy_label: Option<String>,
    busy_started: Option<Instant>,
    rx: Option<Receiver<WorkerEvent>>,
    banner: Option<(bool, String)>,
    last_reveal_path: Option<PathBuf>,
}

impl Default for XceGuiApp {
    fn default() -> Self {
        Self {
            tab: Tab::Pack,
            dark_mode: true,
            pack_inputs: Vec::new(),
            pack_output: None,
            pack_mode: Mode::Ultra,
            pack_dedup: true,
            pack_solid: true,
            pack_recovery: 0,
            pack_time_budget: 0,
            pack_result: None,
            unpack_archive: None,
            unpack_dir: None,
            inspect_archive: None,
            inspect_index: None,
            repair_input: None,
            repair_output: None,
            assoc_status: assoc::status(),
            assoc_context_menu: true,
            assoc_add_path: true,
            busy_label: None,
            busy_started: None,
            rx: None,
            banner: None,
            last_reveal_path: None,
        }
    }
}

fn fmt_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = b as f64;
    let mut idx = 0usize;
    while val >= 1000.0 && idx < UNITS.len() - 1 {
        val /= 1000.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{b} B")
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

fn open_in_file_manager(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        if path.is_file() {
            let _ = Command::new("explorer")
                .arg(format!("/select,{}", path.display()))
                .spawn();
        } else {
            let _ = Command::new("explorer").arg(path).spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        if path.is_file() {
            let _ = Command::new("open").arg("-R").arg(path).spawn();
        } else {
            let _ = Command::new("open").arg(path).spawn();
        }
    }
    #[cfg(target_os = "linux")]
    {
        let dir = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let _ = Command::new("xdg-open").arg(dir).spawn();
    }
}

impl XceGuiApp {
    fn is_busy(&self) -> bool {
        self.busy_label.is_some()
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.rx {
            if let Ok(evt) = rx.try_recv() {
                self.busy_label = None;
                self.busy_started = None;
                self.rx = None;
                match evt {
                    WorkerEvent::PackDone(Ok(res)) => {
                        self.last_reveal_path = Some(res.out_path.clone());
                        let ratio = if res.raw_bytes == 0 {
                            100.0
                        } else {
                            res.archive_bytes as f64 / res.raw_bytes as f64 * 100.0
                        };
                        self.banner = Some((
                            true,
                            format!(
                                "Packed {} file(s) -> {} ({ratio:.2}%)",
                                res.files,
                                fmt_bytes(res.archive_bytes)
                            ),
                        ));
                        self.pack_result = Some(res);
                    }
                    WorkerEvent::PackDone(Err(e))
                    | WorkerEvent::UnpackDone(Err(e))
                    | WorkerEvent::VerifyDone(Err(e))
                    | WorkerEvent::RepairDone(Err(e)) => {
                        self.banner = Some((false, e));
                    }
                    WorkerEvent::UnpackDone(Ok(msg))
                    | WorkerEvent::VerifyDone(Ok(msg))
                    | WorkerEvent::RepairDone(Ok(msg)) => {
                        self.banner = Some((true, msg));
                    }
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() || self.is_busy() {
            return;
        }
        match self.tab {
            Tab::Pack => {
                for p in dropped {
                    if !self.pack_inputs.contains(&p) {
                        self.pack_inputs.push(p);
                    }
                }
                self.suggest_pack_output();
            }
            Tab::Unpack => {
                if let Some(p) = dropped.into_iter().next() {
                    if self.unpack_dir.is_none() {
                        self.unpack_dir = p.parent().map(|d| d.join("extracted"));
                    }
                    self.unpack_archive = Some(p);
                }
            }
            Tab::Inspect => {
                if let Some(p) = dropped.into_iter().next() {
                    self.load_inspect_archive(p);
                }
            }
            Tab::Repair => {
                if let Some(p) = dropped.into_iter().next() {
                    self.set_repair_input(p);
                }
            }
            Tab::Settings => {}
        }
    }

    fn suggest_pack_output(&mut self) {
        if self.pack_output.is_some() || self.pack_inputs.is_empty() {
            return;
        }
        let first = &self.pack_inputs[0];
        let stem = if self.pack_inputs.len() == 1 {
            first
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "archive".to_string())
        } else {
            "bundle".to_string()
        };
        let dir = first
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        self.pack_output = Some(dir.join(format!("{stem}.{DEFAULT_EXT}")));
    }

    fn load_inspect_archive(&mut self, path: PathBuf) {
        match list_archive(&path) {
            Ok(idx) => {
                self.inspect_archive = Some(path);
                self.inspect_index = Some(idx);
                self.banner = None;
            }
            Err(e) => {
                self.inspect_archive = Some(path);
                self.inspect_index = None;
                self.banner = Some((false, format!("{e:#}")));
            }
        }
    }

    fn set_repair_input(&mut self, path: PathBuf) {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "archive".to_string());
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        self.repair_output = Some(dir.join(format!("{stem}.repaired.{DEFAULT_EXT}")));
        self.repair_input = Some(path);
    }

    fn start_pack(&mut self) {
        let Some(out_path) = self.pack_output.clone() else {
            return;
        };
        if self.pack_inputs.is_empty() {
            return;
        }
        let inputs = self.pack_inputs.clone();
        let mode = self.pack_mode;
        let dedup = self.pack_dedup;
        let solid = self.pack_solid;
        let recovery = self.pack_recovery;
        let time_budget = self.pack_time_budget;
        let threads = default_threads();
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some(format!("Compressing with {} ({threads} threads)", mode.label()));
        self.busy_started = Some(Instant::now());
        self.pack_result = None;
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = pack_paths_budgeted(&inputs, &out_path, mode, threads, dedup, solid, recovery, time_budget, false)
                .map(|stats| PackResultView {
                    out_path,
                    files: stats.files,
                    raw_bytes: stats.raw_bytes,
                    archive_bytes: stats.archive_bytes,
                    comp_bytes: stats.comp_bytes,
                    dedup_chunks: stats.dedup_chunks,
                    dedup_saved: stats.dedup_saved_bytes,
                    solid_blocks: stats.solid_blocks,
                    solid_files: stats.solid_files,
                    recovery_pct: stats.recovery_percent,
                    elapsed: stats.elapsed_secs,
                    mode_label: mode.label().to_string(),
                    codecs: stats
                        .codec_counts
                        .iter()
                        .map(|(k, v)| format!("{k} x{v}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::PackDone(res));
        });
    }

    fn start_unpack(&mut self) {
        let Some(archive) = self.unpack_archive.clone() else {
            return;
        };
        let Some(out_dir) = self.unpack_dir.clone() else {
            return;
        };
        self.last_reveal_path = Some(out_dir.clone());
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some("Extracting and verifying BLAKE3 checksums".to_string());
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = (|| -> anyhow::Result<String> {
                let (files, bytes, secs) = if is_stream_archive(&archive).unwrap_or(false) {
                    let mut r = std::io::BufReader::new(std::fs::File::open(&archive)?);
                    unpack_stream(&mut r, &out_dir)?
                } else {
                    unpack_archive(&archive, &out_dir, false)?
                };
                let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
                Ok(format!(
                    "Extracted {files} file(s) ({}) in {secs:.2} s ({spd:.1} MB/s) - BLAKE3 verified",
                    fmt_bytes(bytes)
                ))
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::UnpackDone(res));
        });
    }

    fn start_verify(&mut self) {
        let Some(archive) = self.inspect_archive.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some("Verifying BLAKE3 checksums".to_string());
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = verify_archive(&archive)
                .map(|(files, bytes, secs)| {
                    let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
                    format!(
                        "Integrity OK: {files} file(s) ({}) verified in {secs:.2} s ({spd:.1} MB/s)",
                        fmt_bytes(bytes)
                    )
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::VerifyDone(res));
        });
    }

    fn start_repair(&mut self) {
        let Some(damaged) = self.repair_input.clone() else {
            return;
        };
        let Some(repaired) = self.repair_output.clone() else {
            return;
        };
        self.last_reveal_path = Some(repaired.clone());
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some("Reconstructing damaged shards via Reed-Solomon".to_string());
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = repair_and_verify(&damaged, &repaired)
                .map(|(shards, main_len, files)| {
                    format!(
                        "Repaired {shards} shard(s) and verified {files} file(s) ({})",
                        fmt_bytes(main_len)
                    )
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::RepairDone(res));
        });
    }

    fn draw_pack_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        ui.label(RichText::new("Pack files").font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new("Create a lossless .xce archive with adaptive multi-engine compression.").size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        // Card 1: Sources
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Files & folders").size(14.0).color(p.text_primary));
                    let sub = if self.pack_inputs.is_empty() {
                        "Drag and drop items into this window, or browse.".to_string()
                    } else {
                        format!("{} item(s) selected", self.pack_inputs.len())
                    };
                    ui.label(RichText::new(sub).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.pack_inputs.is_empty()
                        && secondary_button(ui, p, !self.is_busy(), "Clear")
                    {
                        self.pack_inputs.clear();
                        self.pack_output = None;
                        self.pack_result = None;
                    }
                    if secondary_button(ui, p, !self.is_busy(), "Add folder") {
                        if let Some(dir) = FileDialog::new().set_title("XCE - Select Folder").pick_folder() {
                            if !self.pack_inputs.contains(&dir) {
                                self.pack_inputs.push(dir);
                            }
                            self.suggest_pack_output();
                        }
                    }
                    if secondary_button(ui, p, !self.is_busy(), "Add files") {
                        if let Some(files) = FileDialog::new().set_title("XCE - Select File(s)").pick_files() {
                            for f in files {
                                if !self.pack_inputs.contains(&f) {
                                    self.pack_inputs.push(f);
                                }
                            }
                            self.suggest_pack_output();
                        }
                    }
                });
            });
            if !self.pack_inputs.is_empty() {
                ui.add_space(8.0);
                egui::Frame::new()
                    .fill(p.subtle_bg)
                    .stroke(Stroke::new(1.0, p.card_stroke))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height(84.0).show(ui, |ui| {
                            for path in &self.pack_inputs {
                                ui.label(RichText::new(path.display().to_string()).size(12.0).color(p.text_secondary));
                            }
                        });
                    });
            }
        });
        ui.add_space(6.0);

        // Card 2: Output location
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Output archive").size(14.0).color(p.text_primary));
                    let path_txt = self
                        .pack_output
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| "Not chosen yet".to_string());
                    ui.label(RichText::new(path_txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), "Save as...") {
                        let def_name = self
                            .pack_output
                            .as_ref()
                            .and_then(|x| x.file_name())
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| format!("archive.{DEFAULT_EXT}"));
                        if let Some(mut out) = FileDialog::new()
                            .set_title("XCE - Save Archive As")
                            .set_file_name(&def_name)
                            .add_filter("XCE Archive", &[DEFAULT_EXT])
                            .save_file()
                        {
                            if out.extension().is_none() {
                                out.set_extension(DEFAULT_EXT);
                            }
                            self.pack_output = Some(out);
                        }
                    }
                });
            });
        });
        ui.add_space(6.0);

        // Card 3: Compression strength
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Compression strength").size(14.0).color(p.text_primary));
            ui.label(RichText::new("Weaker modes are faster; stronger modes race more lossless engines.").size(12.0).color(p.text_secondary));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (m, title) in [
                    (Mode::Fast, "Fast"),
                    (Mode::Balanced, "Balanced"),
                    (Mode::Extreme, "Extreme"),
                    (Mode::Ultra, "Ultra"),
                    (Mode::Max, "Max"),
                ] {
                    let sel = self.pack_mode == m;
                    let fill = if sel { p.accent } else { p.subtle_bg };
                    let fg = if sel { p.accent_text } else { p.text_primary };
                    let stroke = if sel { Stroke::NONE } else { Stroke::new(1.0, p.card_stroke) };
                    let btn = egui::Button::new(RichText::new(title).size(13.0).color(fg))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(5))
                        .min_size(Vec2::new(82.0, 30.0));
                    if ui.add_enabled(!self.is_busy(), btn).clicked() {
                        self.pack_mode = m;
                    }
                }
            });
            if self.pack_mode == Mode::Max {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Max time budget (0 = auto-stop at limit):")
                            .size(12.5)
                            .color(p.text_secondary),
                    );
                    ui.add_enabled(
                        !self.is_busy(),
                        egui::Slider::new(&mut self.pack_time_budget, 0..=3600).suffix(" s"),
                    );
                });
            }
        });
        ui.add_space(6.0);

        // Card 4: Solid & Dedup toggles
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let busy = self.is_busy();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Solid cross-file compression").size(14.0).color(p.text_primary));
                    ui.label(RichText::new("Group and sort similar files into shared compression blocks.").size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(if self.pack_solid { "On" } else { "Off" }).size(12.5).color(p.text_secondary));
                    fluent_toggle(ui, p, &mut self.pack_solid, !busy);
                });
            });
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("FastCDC deduplication").size(14.0).color(p.text_primary));
                    ui.label(RichText::new("Store identical content chunks only once across files.").size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(if self.pack_dedup { "On" } else { "Off" }).size(12.5).color(p.text_secondary));
                    fluent_toggle(ui, p, &mut self.pack_dedup, !busy);
                });
            });
        });
        ui.add_space(6.0);

        // Card 5: Recovery record slider
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Reed-Solomon recovery record").size(14.0).color(p.text_primary));
                    ui.label(RichText::new("Adds parity data to repair corrupted bytes later (0% = off).").size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled(
                        !self.is_busy(),
                        egui::Slider::new(&mut self.pack_recovery, 0..=50).suffix("%"),
                    );
                });
            });
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let can_run = !self.is_busy() && !self.pack_inputs.is_empty() && self.pack_output.is_some();
            if accent_button(ui, p, can_run, "Compress", 132.0) {
                self.start_pack();
            }
            if let Some(res) = &self.pack_result {
                if secondary_button(ui, p, true, "Show in Explorer") {
                    open_in_file_manager(&res.out_path);
                }
            }
        });

        if let Some(res) = &self.pack_result {
            ui.add_space(8.0);
            win11_card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let ratio = if res.raw_bytes == 0 {
                    100.0
                } else {
                    res.archive_bytes as f64 / res.raw_bytes as f64 * 100.0
                };
                ui.label(RichText::new(format!(
                    "[{}] {}  ->  {} ({ratio:.2}%, payload {})  |  {:.2} s  |  {}",
                    res.mode_label,
                    fmt_bytes(res.raw_bytes),
                    fmt_bytes(res.archive_bytes),
                    fmt_bytes(res.comp_bytes),
                    res.elapsed,
                    res.codecs
                )).size(13.0).color(p.text_primary));
                if res.solid_blocks > 0 {
                    ui.label(RichText::new(format!(
                        "Solid merged {} file(s) into {} shared block(s)",
                        res.solid_files, res.solid_blocks
                    )).size(12.0).color(p.text_secondary));
                }
                if res.dedup_chunks > 0 {
                    ui.label(RichText::new(format!(
                        "Saved {} from {} duplicate chunk(s)",
                        fmt_bytes(res.dedup_saved),
                        res.dedup_chunks
                    )).size(12.0).color(p.text_secondary));
                }
                if res.recovery_pct > 0 {
                    ui.label(RichText::new(format!(
                        "Reed-Solomon ~{}% recovery record attached (REC!)",
                        res.recovery_pct
                    )).size(12.0).color(p.text_secondary));
                }
            });
        }
    }

    fn draw_unpack_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        ui.label(RichText::new("Unpack archive").font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new("Extract .xce files with automatic stream detection and BLAKE3 verification.").size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Archive file").size(14.0).color(p.text_primary));
                    let txt = self
                        .unpack_archive
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| "Drop an .xce file here or browse.".to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), "Browse...") {
                        if let Some(f) = FileDialog::new()
                            .set_title("XCE - Select Archive")
                            .add_filter("XCE Archive", &[DEFAULT_EXT])
                            .add_filter("All Files", &["*"])
                            .pick_file()
                        {
                            if self.unpack_dir.is_none() {
                                self.unpack_dir = f.parent().map(|d| d.join("extracted"));
                            }
                            self.unpack_archive = Some(f);
                        }
                    }
                });
            });
        });
        ui.add_space(6.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Destination folder").size(14.0).color(p.text_primary));
                    let txt = self
                        .unpack_dir
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| "Not chosen yet".to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), "Choose folder") {
                        if let Some(d) = FileDialog::new().set_title("XCE - Destination").pick_folder() {
                            self.unpack_dir = Some(d);
                        }
                    }
                });
            });
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let can_run = !self.is_busy() && self.unpack_archive.is_some() && self.unpack_dir.is_some();
            if accent_button(ui, p, can_run, "Extract", 132.0) {
                self.start_unpack();
            }
            if let Some(path) = &self.last_reveal_path {
                if self.banner.as_ref().map(|(ok, _)| *ok).unwrap_or(false)
                    && secondary_button(ui, p, true, "Open folder")
                {
                    open_in_file_manager(path);
                }
            }
        });
    }

    fn draw_inspect_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        ui.label(RichText::new("Inspect & verify").font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new("View contents, codecs used, and verify full BLAKE3 integrity.").size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Archive file").size(14.0).color(p.text_primary));
                    let txt = self
                        .inspect_archive
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| "Drop an .xce file here or browse.".to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if accent_button(
                        ui,
                        p,
                        !self.is_busy() && self.inspect_archive.is_some(),
                        "Verify",
                        92.0,
                    ) {
                        self.start_verify();
                    }
                    if secondary_button(ui, p, !self.is_busy(), "Browse...") {
                        if let Some(f) = FileDialog::new()
                            .set_title("XCE - Inspect Archive")
                            .add_filter("XCE Archive", &[DEFAULT_EXT])
                            .pick_file()
                        {
                            self.load_inspect_archive(f);
                        }
                    }
                });
            });
        });

        if let Some(index) = &self.inspect_index {
            ui.add_space(8.0);
            win11_card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{} file(s)  |  {}", index.entries.len(), index.created_with)).size(12.0).color(p.text_secondary));
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    egui::Grid::new("win11_grid").striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                        ui.label(RichText::new("Codec").size(12.5).color(p.text_secondary));
                        ui.label(RichText::new("Original").size(12.5).color(p.text_secondary));
                        ui.label(RichText::new("Stored").size(12.5).color(p.text_secondary));
                        ui.label(RichText::new("Ratio").size(12.5).color(p.text_secondary));
                        ui.label(RichText::new("Path").size(12.5).color(p.text_secondary));
                        ui.end_row();
                        for e in &index.entries {
                            let comp: u64 = e.chunks.iter().map(|c| c.comp_len).sum();
                            let r = if e.orig_size == 0 {
                                100.0
                            } else {
                                comp as f64 / e.orig_size as f64 * 100.0
                            };
                            ui.label(RichText::new(&e.codec_summary).color(p.accent));
                            ui.label(fmt_bytes(e.orig_size));
                            ui.label(fmt_bytes(comp));
                            ui.label(format!("{r:.2}%"));
                            ui.label(&e.rel_path);
                            ui.end_row();
                        }
                    });
                });
            });
        }
    }

    fn draw_repair_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        ui.label(RichText::new("Repair archive").font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new("Reconstruct corrupted shards from an embedded Reed-Solomon REC! record.").size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Damaged archive").size(14.0).color(p.text_primary));
                    let txt = self
                        .repair_input
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| "Select a corrupted .xce file.".to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), "Browse...") {
                        if let Some(f) = FileDialog::new()
                            .set_title("XCE - Select Damaged Archive")
                            .add_filter("XCE Archive", &[DEFAULT_EXT])
                            .pick_file()
                        {
                            self.set_repair_input(f);
                        }
                    }
                });
            });
        });
        ui.add_space(6.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Save repaired archive").size(14.0).color(p.text_primary));
                    let txt = self
                        .repair_output
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| "Not chosen yet".to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), "Save as...") {
                        if let Some(mut out) = FileDialog::new()
                            .set_title("XCE - Save Repaired Archive")
                            .add_filter("XCE Archive", &[DEFAULT_EXT])
                            .save_file()
                        {
                            if out.extension().is_none() {
                                out.set_extension(DEFAULT_EXT);
                            }
                            self.repair_output = Some(out);
                        }
                    }
                });
            });
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let can_run = !self.is_busy() && self.repair_input.is_some() && self.repair_output.is_some();
            if accent_button(ui, p, can_run, "Repair", 132.0) {
                self.start_repair();
            }
            if let Some(path) = &self.last_reveal_path {
                if self.banner.as_ref().map(|(ok, _)| *ok).unwrap_or(false)
                    && secondary_button(ui, p, true, "Show in Explorer")
                {
                    open_in_file_manager(path);
                }
            }
        });
    }

    fn draw_settings_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        ui.label(RichText::new("Settings").font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new("Windows global .xce association and Explorer integration (no admin required).").size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let state_text = if !self.assoc_status.supported {
                "Windows only".to_string()
            } else if self.assoc_status.registered {
                "Registered (HKCU)".to_string()
            } else {
                "Not registered".to_string()
            };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(".xce global file association").size(14.0).color(p.text_primary));
                    ui.label(
                        RichText::new(format!(
                            "Status: {state_text}  |  User PATH: {}",
                            if self.assoc_status.in_user_path { "Yes" } else { "No" }
                        ))
                        .size(12.0)
                        .color(p.text_secondary),
                    );
                });
            });
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Explorer right-click \"Compress with XCE\"").size(13.5).color(p.text_primary));
                    ui.label(RichText::new("Adds context menu entry on all files and folders.").size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    fluent_toggle(ui, p, &mut self.assoc_context_menu, self.assoc_status.supported);
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Add `xce` directory to user PATH").size(13.5).color(p.text_primary));
                    ui.label(RichText::new("Use `xce` directly in any new terminal window.").size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    fluent_toggle(ui, p, &mut self.assoc_add_path, self.assoc_status.supported);
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if accent_button(
                    ui,
                    p,
                    self.assoc_status.supported,
                    "Register .xce",
                    140.0,
                ) {
                    match assoc::install(self.assoc_context_menu, self.assoc_add_path) {
                        Ok(msg) => {
                            self.assoc_status = assoc::status();
                            self.banner = Some((true, msg));
                        }
                        Err(e) => self.banner = Some((false, format!("{e:#}"))),
                    }
                }
                if secondary_button(ui, p, self.assoc_status.supported, "Remove association") {
                    match assoc::remove() {
                        Ok(msg) => {
                            self.assoc_status = assoc::status();
                            self.banner = Some((true, msg));
                        }
                        Err(e) => self.banner = Some((false, format!("{e:#}"))),
                    }
                }
            });
        });
    }
}

impl eframe::App for XceGuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = if self.dark_mode {
            FluentPalette::dark()
        } else {
            FluentPalette::light()
        };
        apply_fluent_theme(&ctx, p);
        self.poll_worker(&ctx);
        self.handle_dropped_files(&ctx);

        // Windows 11 Settings 風格左側導覽欄
        egui::Panel::left("fluent_nav")
            .resizable(false)
            .exact_size(196.0)
            .frame(egui::Frame::new().fill(p.mica_base).inner_margin(Margin::symmetric(10, 14)))
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.label(RichText::new("XCE").font(FontId::proportional(20.0)).color(p.text_primary));
                });
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Compression Engine").size(11.5).color(p.text_secondary));
                });
                ui.add_space(16.0);

                let enabled = !self.is_busy();
                if nav_item(ui, p, self.tab == Tab::Pack, enabled, "+", "Pack") {
                    self.tab = Tab::Pack;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Unpack, enabled, "v", "Unpack") {
                    self.tab = Tab::Unpack;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Inspect, enabled, "#", "Inspect") {
                    self.tab = Tab::Inspect;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Repair, enabled, "*", "Repair") {
                    self.tab = Tab::Repair;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Settings, enabled, "@", "Settings") {
                    self.tab = Tab::Settings;
                    self.assoc_status = assoc::status();
                    self.banner = None;
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).size(11.5).color(p.text_secondary));
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(if self.dark_mode { "Dark" } else { "Light" }).size(12.5).color(p.text_secondary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            fluent_toggle(ui, p, &mut self.dark_mode, true);
                        });
                    });
                });
            });

        // 右側主內容區
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.mica_base).inner_margin(Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    match self.tab {
                        Tab::Pack => self.draw_pack_page(ui, p),
                        Tab::Unpack => self.draw_unpack_page(ui, p),
                        Tab::Inspect => self.draw_inspect_page(ui, p),
                        Tab::Repair => self.draw_repair_page(ui, p),
                        Tab::Settings => self.draw_settings_page(ui, p),
                    }

                    if let Some(label) = &self.busy_label {
                        let elapsed = self
                            .busy_started
                            .map(|t| t.elapsed().as_secs_f32())
                            .unwrap_or(0.0);
                        ui.add_space(12.0);
                        win11_card(p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(format!("{label}  ({elapsed:.1} s)")).size(13.0).color(p.accent));
                            });
                        });
                    }

                    if let Some((ok, msg)) = &self.banner {
                        ui.add_space(10.0);
                        let (fg, bg) = if *ok {
                            (p.ok_fg, p.ok_bg)
                        } else {
                            (p.err_fg, p.err_bg)
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .stroke(Stroke::new(1.0, fg.gamma_multiply(0.45)))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(msg).size(13.0).color(fg));
                            });
                    }
                });
            });
    }
}

fn build_initial_app() -> XceGuiApp {
    let mut app = XceGuiApp::default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return app;
    }
    match args[0].as_str() {
        "--pack" if args.len() >= 2 => {
            app.tab = Tab::Pack;
            for raw in &args[1..] {
                let p = PathBuf::from(raw);
                if p.exists() && !app.pack_inputs.contains(&p) {
                    app.pack_inputs.push(p);
                }
            }
            app.suggest_pack_output();
        }
        "--unpack" if args.len() >= 2 => {
            let p = PathBuf::from(&args[1]);
            app.tab = Tab::Unpack;
            if p.exists() {
                app.unpack_dir = p.parent().map(|d| d.join("extracted"));
                app.unpack_archive = Some(p);
            }
        }
        raw => {
            // 雙擊 .xce 檔時預設載入 Inspect 分頁顯示完整內容與一鍵 Verify
            let p = PathBuf::from(raw);
            if p.exists() {
                app.tab = Tab::Inspect;
                app.load_inspect_archive(p);
            }
        }
    }
    app
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("XCE")
            .with_inner_size([840.0, 560.0])
            .with_min_inner_size([680.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "XCE",
        options,
        Box::new(|cc| {
            setup_fonts(&cc.egui_ctx);
            apply_fluent_theme(&cc.egui_ctx, FluentPalette::dark());
            Ok(Box::new(build_initial_app()))
        }),
    )
}
