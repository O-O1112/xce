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

use xce::app_freezer::{
    app_runtime_state, cache_status, clear_app_cache, create_shortcut, desktop_dir,
    evict_lru_cache, freeze_app, has_overlay_data, load_cache_config, load_registry,
    remove_registry_entry, run_app, save_cache_config, scan_candidate_exes, AppPaths, AppRecord,
    AppRuntimeState, CacheConfig, CacheStatus, FreezeOptions,
};
use xce::codec_zstd::{default_threads, Mode};
use xce::constants::DEFAULT_EXT;
use xce::foreign::{detect_foreign_format, extract_foreign, list_foreign, ForeignEntry};
use xce::format::ArchiveIndex;
use xce::i18n::Lang;
use xce::{
    assoc, is_stream_archive, list_archive_with_password, pack_paths_full,
    repair_and_verify_with_password, unpack_archive_with_password, unpack_stream,
    verify_archive_with_password,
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

/// 手繪 Windows 11 原生風格 Fluent 滑桿（清晰軌道 + 藍色進度條 + 圓鈕 + 數值徽章）。
fn fluent_slider(
    ui: &mut egui::Ui,
    p: FluentPalette,
    value: &mut u64,
    max: u64,
    suffix: &str,
    track_width: f32,
    enabled: bool,
) -> egui::Response {
    let height = 24.0;
    let badge_w = 52.0;
    let desired = Vec2::new(track_width + 10.0 + badge_w, height);
    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(desired, sense);
    let track_left = rect.left() + 8.0;
    let track_right = rect.left() + track_width - 8.0;
    let track_y = rect.center().y;

    if enabled && (resp.clicked() || resp.dragged()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - track_left) / (track_right - track_left).max(1.0)).clamp(0.0, 1.0);
            let new_val = (t * max as f32).round() as u64;
            if new_val != *value {
                *value = new_val;
                resp.mark_changed();
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let t = if max == 0 {
            0.0
        } else {
            (*value as f32 / max as f32).clamp(0.0, 1.0)
        };
        let knob_x = egui::lerp(track_left..=track_right, t);
        let rail_h = 4.0;
        let rail_color = if p.is_dark {
            Color32::from_rgb(112, 112, 112)
        } else {
            Color32::from_rgb(172, 172, 172)
        };
        let rail_rect = Rect::from_min_max(
            egui::pos2(track_left, track_y - rail_h * 0.5),
            egui::pos2(track_right, track_y + rail_h * 0.5),
        );
        ui.painter()
            .rect_filled(rail_rect, CornerRadius::same(2), rail_color);

        if knob_x > track_left {
            let fill_rect = Rect::from_min_max(
                egui::pos2(track_left, track_y - rail_h * 0.5),
                egui::pos2(knob_x, track_y + rail_h * 0.5),
            );
            ui.painter()
                .rect_filled(fill_rect, CornerRadius::same(2), p.accent);
        }

        let outer_r = if resp.hovered() && enabled { 9.0 } else { 8.0 };
        let inner_r = if resp.dragged() {
            3.8
        } else if resp.hovered() && enabled {
            5.5
        } else {
            4.5
        };
        let outer_bg = if p.is_dark {
            Color32::from_rgb(69, 69, 69)
        } else {
            Color32::from_rgb(255, 255, 255)
        };
        let outer_stroke = Stroke::new(
            1.0,
            if p.is_dark {
                Color32::from_rgb(130, 130, 130)
            } else {
                Color32::from_rgb(196, 196, 196)
            },
        );
        let center = egui::pos2(knob_x, track_y);
        ui.painter().circle(center, outer_r, outer_bg, outer_stroke);
        ui.painter().circle_filled(center, inner_r, p.accent);

        let badge_rect = Rect::from_center_size(
            egui::pos2(rect.right() - badge_w * 0.5, track_y),
            Vec2::new(badge_w, 22.0),
        );
        ui.painter().rect(
            badge_rect,
            CornerRadius::same(4),
            p.subtle_bg,
            Stroke::new(1.0, p.card_stroke),
            StrokeKind::Inside,
        );
        ui.painter().text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("{value}{suffix}"),
            FontId::proportional(12.0),
            p.text_primary,
        );
    }

    resp
}

fn draw_nav_icon(painter: &egui::Painter, center: egui::Pos2, tab: Tab, color: Color32) {
    let s = Stroke::new(1.35, color);
    let cx = center.x;
    let cy = center.y;
    match tab {
        Tab::Pack => {
            // 封存箱 + 向下收納箭頭
            let box_rect = Rect::from_center_size(egui::pos2(cx, cy + 1.0), Vec2::new(12.0, 10.0));
            painter.rect_stroke(box_rect, CornerRadius::same(2), s, StrokeKind::Middle);
            painter.line_segment([egui::pos2(cx, cy - 6.0), egui::pos2(cx, cy + 2.5)], s);
            painter.line_segment([egui::pos2(cx - 2.6, cy), egui::pos2(cx, cy + 2.6)], s);
            painter.line_segment([egui::pos2(cx + 2.6, cy), egui::pos2(cx, cy + 2.6)], s);
        }
        Tab::Unpack => {
            // 托盤 + 向上釋放箭頭
            painter.line_segment([egui::pos2(cx - 5.5, cy + 5.0), egui::pos2(cx + 5.5, cy + 5.0)], s);
            painter.line_segment([egui::pos2(cx - 5.5, cy + 2.0), egui::pos2(cx - 5.5, cy + 5.0)], s);
            painter.line_segment([egui::pos2(cx + 5.5, cy + 2.0), egui::pos2(cx + 5.5, cy + 5.0)], s);
            painter.line_segment([egui::pos2(cx, cy + 2.0), egui::pos2(cx, cy - 5.5)], s);
            painter.line_segment([egui::pos2(cx - 3.0, cy - 2.6), egui::pos2(cx, cy - 5.6)], s);
            painter.line_segment([egui::pos2(cx + 3.0, cy - 2.6), egui::pos2(cx, cy - 5.6)], s);
        }
        Tab::Inspect => {
            // 放大鏡
            painter.circle_stroke(egui::pos2(cx - 1.2, cy - 1.2), 4.4, s);
            painter.line_segment(
                [egui::pos2(cx + 2.0, cy + 2.0), egui::pos2(cx + 5.6, cy + 5.6)],
                s,
            );
        }
        Tab::Repair => {
            // 防護盾牌 + 十字
            let pts = [
                egui::pos2(cx, cy - 6.0),
                egui::pos2(cx + 5.2, cy - 3.8),
                egui::pos2(cx + 4.8, cy + 1.4),
                egui::pos2(cx, cy + 6.0),
                egui::pos2(cx - 4.8, cy + 1.4),
                egui::pos2(cx - 5.2, cy - 3.8),
            ];
            for i in 0..pts.len() {
                painter.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
            }
            painter.line_segment([egui::pos2(cx, cy - 2.5), egui::pos2(cx, cy + 2.3)], s);
            painter.line_segment([egui::pos2(cx - 2.4, cy - 0.1), egui::pos2(cx + 2.4, cy - 0.1)], s);
        }
        Tab::Apps => {
            // 2x2 應用庫圓角方格
            for dx in [-3.4_f32, 3.4_f32] {
                for dy in [-3.4_f32, 3.4_f32] {
                    let r = Rect::from_center_size(egui::pos2(cx + dx, cy + dy), Vec2::splat(4.8));
                    painter.rect_stroke(r, CornerRadius::same(1), s, StrokeKind::Middle);
                }
            }
        }
        Tab::Settings => {
            // 雙水平滑桿設定圖示
            painter.line_segment([egui::pos2(cx - 6.0, cy - 3.0), egui::pos2(cx + 6.0, cy - 3.0)], s);
            painter.circle(egui::pos2(cx - 2.0, cy - 3.0), 2.1, p_knob_fill(color), s);
            painter.line_segment([egui::pos2(cx - 6.0, cy + 3.0), egui::pos2(cx + 6.0, cy + 3.0)], s);
            painter.circle(egui::pos2(cx + 2.2, cy + 3.0), 2.1, p_knob_fill(color), s);
        }
    }
}

fn p_knob_fill(c: Color32) -> Color32 {
    c.gamma_multiply(0.18)
}

/// Windows 11 Settings 風格的側邊導覽按鈕（含左側藍色圓角指示條與幾何向量圖示）。
fn nav_item(ui: &mut egui::Ui, p: FluentPalette, selected: bool, enabled: bool, tab: Tab, label: &str) -> bool {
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
        let icon_color = if selected {
            p.accent
        } else if resp.hovered() && enabled {
            p.text_primary
        } else {
            p.text_secondary
        };
        let text_color = if selected || (resp.hovered() && enabled) {
            p.text_primary
        } else {
            p.text_secondary
        };
        draw_nav_icon(
            ui.painter(),
            egui::pos2(rect.left() + 20.0, rect.center().y),
            tab,
            icon_color,
        );
        ui.painter().text(
            egui::pos2(rect.left() + 38.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.5),
            text_color,
        );
    }

    resp.clicked() && enabled
}

fn mode_display_label(mode: Mode, lang: Lang) -> &'static str {
    match (mode, lang) {
        (Mode::Fast, Lang::ZhTw) => "極速 Fast",
        (Mode::Balanced, Lang::ZhTw) => "平衡 Balanced",
        (Mode::Extreme, Lang::ZhTw) => "極限 Extreme",
        (Mode::Ultra, Lang::ZhTw) => "超極限 Ultra",
        (Mode::Max, Lang::ZhTw) => "終極 Max",
        (Mode::Fast, Lang::En) => "Fast",
        (Mode::Balanced, Lang::En) => "Balanced",
        (Mode::Extreme, Lang::En) => "Extreme",
        (Mode::Ultra, Lang::En) => "Ultra",
        (Mode::Max, Lang::En) => "Max",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Pack,
    Unpack,
    Inspect,
    Repair,
    Apps,
    Settings,
}

enum WorkerEvent {
    PackDone(Result<PackResultView, String>),
    UnpackDone(Result<String, String>),
    VerifyDone(Result<String, String>),
    RepairDone(Result<String, String>),
    FreezeDone(Result<String, String>),
    LaunchDone(Result<String, String>),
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
    mode: Mode,
    codecs: String,
}

struct XceGuiApp {
    tab: Tab,
    lang: Lang,
    dark_mode: bool,
    pack_inputs: Vec<PathBuf>,
    pack_output: Option<PathBuf>,
    pack_mode: Mode,
    pack_dedup: bool,
    pack_solid: bool,
    pack_recovery: u8,
    pack_time_budget: u64,
    pack_encrypt: bool,
    pack_password: String,
    pack_password_confirm: String,
    pack_result: Option<PackResultView>,
    unpack_archive: Option<PathBuf>,
    unpack_dir: Option<PathBuf>,
    unpack_password: String,
    inspect_archive: Option<PathBuf>,
    inspect_index: Option<ArchiveIndex>,
    inspect_foreign: Option<(String, Vec<ForeignEntry>)>,
    inspect_password: String,
    repair_input: Option<PathBuf>,
    repair_output: Option<PathBuf>,
    assoc_status: assoc::AssocStatus,
    assoc_context_menu: bool,
    assoc_add_path: bool,
    app_paths: AppPaths,
    apps_list: Vec<AppRecord>,
    cache_cfg: CacheConfig,
    cache_info: CacheStatus,
    freeze_dir: Option<PathBuf>,
    freeze_exes: Vec<String>,
    freeze_exe_idx: usize,
    freeze_name: String,
    freeze_out: Option<PathBuf>,
    freeze_mode: Mode,
    freeze_overlay: bool,
    freeze_shortcut: bool,
    busy_label: Option<String>,
    busy_started: Option<Instant>,
    rx: Option<Receiver<WorkerEvent>>,
    banner: Option<(bool, String)>,
    last_reveal_path: Option<PathBuf>,
}

impl Default for XceGuiApp {
    fn default() -> Self {
        let app_paths = AppPaths::default_system();
        let apps_list = load_registry(&app_paths);
        let cache_cfg = load_cache_config(&app_paths);
        let cache_info = cache_status(&app_paths);
        Self {
            tab: Tab::Pack,
            lang: Lang::load(),
            dark_mode: true,
            pack_inputs: Vec::new(),
            pack_output: None,
            pack_mode: Mode::Ultra,
            pack_dedup: true,
            pack_solid: true,
            pack_recovery: 0,
            pack_time_budget: 0,
            pack_encrypt: false,
            pack_password: String::new(),
            pack_password_confirm: String::new(),
            pack_result: None,
            unpack_archive: None,
            unpack_dir: None,
            unpack_password: String::new(),
            inspect_archive: None,
            inspect_index: None,
            inspect_foreign: None,
            inspect_password: String::new(),
            repair_input: None,
            repair_output: None,
            assoc_status: assoc::status(),
            assoc_context_menu: true,
            assoc_add_path: true,
            app_paths,
            apps_list,
            cache_cfg,
            cache_info,
            freeze_dir: None,
            freeze_exes: Vec::new(),
            freeze_exe_idx: 0,
            freeze_name: String::new(),
            freeze_out: None,
            freeze_mode: Mode::Ultra,
            freeze_overlay: true,
            freeze_shortcut: true,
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
                        let banner_msg = if self.lang == Lang::ZhTw {
                            format!(
                                "已壓縮 {} 個檔案 -> {}（壓縮率 {ratio:.2}%）",
                                res.files,
                                fmt_bytes(res.archive_bytes)
                            )
                        } else {
                            format!(
                                "Packed {} file(s) -> {} ({ratio:.2}%)",
                                res.files,
                                fmt_bytes(res.archive_bytes)
                            )
                        };
                        self.banner = Some((true, banner_msg));
                        self.pack_result = Some(res);
                    }
                    WorkerEvent::PackDone(Err(e))
                    | WorkerEvent::UnpackDone(Err(e))
                    | WorkerEvent::VerifyDone(Err(e))
                    | WorkerEvent::RepairDone(Err(e))
                    | WorkerEvent::FreezeDone(Err(e))
                    | WorkerEvent::LaunchDone(Err(e)) => {
                        self.banner = Some((false, e));
                        self.refresh_apps();
                    }
                    WorkerEvent::UnpackDone(Ok(msg))
                    | WorkerEvent::VerifyDone(Ok(msg))
                    | WorkerEvent::RepairDone(Ok(msg)) => {
                        self.banner = Some((true, msg));
                    }
                    WorkerEvent::FreezeDone(Ok(msg)) | WorkerEvent::LaunchDone(Ok(msg)) => {
                        self.banner = Some((true, msg));
                        self.refresh_apps();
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
            Tab::Apps => {
                if let Some(p) = dropped.into_iter().next() {
                    if p.is_dir() {
                        self.set_freeze_dir(p);
                    }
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
        let pw_opt = if self.inspect_password.is_empty() {
            None
        } else {
            Some(self.inspect_password.as_str())
        };
        if detect_foreign_format(&path).is_some() {
            match list_foreign(&path, pw_opt) {
                Ok((fmt, entries)) => {
                    self.inspect_archive = Some(path);
                    self.inspect_index = None;
                    self.inspect_foreign = Some((fmt.label().to_string(), entries));
                    self.banner = None;
                }
                Err(e) => {
                    self.inspect_archive = Some(path);
                    self.inspect_index = None;
                    self.inspect_foreign = None;
                    self.banner = Some((false, format!("{e:#}")));
                }
            }
            return;
        }
        match list_archive_with_password(&path, pw_opt) {
            Ok(idx) => {
                self.inspect_archive = Some(path);
                self.inspect_index = Some(idx);
                self.inspect_foreign = None;
                self.banner = None;
            }
            Err(e) => {
                self.inspect_archive = Some(path);
                self.inspect_index = None;
                self.inspect_foreign = None;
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
        let pw_opt = if self.pack_encrypt {
            if self.pack_password.is_empty() {
                self.banner = Some((
                    false,
                    self.lang
                        .t("已開啟密碼保護，請輸入密碼。", "Encryption is enabled; please enter a password.")
                        .to_string(),
                ));
                return;
            }
            if self.pack_password != self.pack_password_confirm {
                self.banner = Some((
                    false,
                    self.lang
                        .t("兩次輸入的密碼不一致。", "Passwords do not match.")
                        .to_string(),
                ));
                return;
            }
            Some(self.pack_password.clone())
        } else {
            None
        };
        let inputs = self.pack_inputs.clone();
        let mode = self.pack_mode;
        let dedup = self.pack_dedup;
        let solid = self.pack_solid;
        let recovery = self.pack_recovery;
        let time_budget = self.pack_time_budget;
        let threads = default_threads();
        let lang = self.lang;
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some(if lang == Lang::ZhTw {
            format!("正在以「{}」模式壓縮（{threads} 執行緒）", mode_display_label(mode, lang))
        } else {
            format!("Compressing with {} ({threads} threads)", mode_display_label(mode, lang))
        });
        self.busy_started = Some(Instant::now());
        self.pack_result = None;
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = pack_paths_full(
                &inputs,
                &out_path,
                mode,
                threads,
                dedup,
                solid,
                recovery,
                time_budget,
                false,
                None,
                pw_opt.as_deref(),
            )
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
                    mode,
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
        let pw_opt = if self.unpack_password.is_empty() {
            None
        } else {
            Some(self.unpack_password.clone())
        };
        let lang = self.lang;
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some(
            lang.t("正在解壓縮並驗證完整性", "Extracting and verifying integrity")
                .to_string(),
        );
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = (|| -> anyhow::Result<String> {
                if detect_foreign_format(&archive).is_some() {
                    let (fmt, files, bytes, secs) =
                        extract_foreign(&archive, &out_dir, pw_opt.as_deref())?;
                    let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
                    return if lang == Lang::ZhTw {
                        Ok(format!(
                            "已解壓 [{}] {files} 個檔案（{}），耗時 {secs:.2} 秒（{spd:.1} MB/s）",
                            fmt.label(),
                            fmt_bytes(bytes)
                        ))
                    } else {
                        Ok(format!(
                            "Extracted [{}] {files} file(s) ({}) in {secs:.2} s ({spd:.1} MB/s)",
                            fmt.label(),
                            fmt_bytes(bytes)
                        ))
                    };
                }
                let (files, bytes, secs) = if is_stream_archive(&archive).unwrap_or(false) {
                    let mut r = std::io::BufReader::new(std::fs::File::open(&archive)?);
                    unpack_stream(&mut r, &out_dir)?
                } else {
                    unpack_archive_with_password(&archive, &out_dir, false, pw_opt.as_deref())?
                };
                let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
                if lang == Lang::ZhTw {
                    Ok(format!(
                        "已解壓 {files} 個檔案（{}），耗時 {secs:.2} 秒（{spd:.1} MB/s）- BLAKE3 驗證通過",
                        fmt_bytes(bytes)
                    ))
                } else {
                    Ok(format!(
                        "Extracted {files} file(s) ({}) in {secs:.2} s ({spd:.1} MB/s) - BLAKE3 verified",
                        fmt_bytes(bytes)
                    ))
                }
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::UnpackDone(res));
        });
    }

    fn start_verify(&mut self) {
        let Some(archive) = self.inspect_archive.clone() else {
            return;
        };
        let pw_opt = if self.inspect_password.is_empty() {
            None
        } else {
            Some(self.inspect_password.clone())
        };
        let lang = self.lang;
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some(
            lang.t("正在驗證 BLAKE3 完整性校驗碼", "Verifying BLAKE3 checksums")
                .to_string(),
        );
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = verify_archive_with_password(&archive, pw_opt.as_deref())
                .map(|(files, bytes, secs)| {
                    let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
                    if lang == Lang::ZhTw {
                        format!(
                            "完整性驗證通過：{files} 個檔案（{}），耗時 {secs:.2} 秒（{spd:.1} MB/s）",
                            fmt_bytes(bytes)
                        )
                    } else {
                        format!(
                            "Integrity OK: {files} file(s) ({}) verified in {secs:.2} s ({spd:.1} MB/s)",
                            fmt_bytes(bytes)
                        )
                    }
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
        let lang = self.lang;
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some(
            lang.t(
                "正在透過 Reed-Solomon 恢復記錄重建損壞區塊",
                "Reconstructing damaged shards via Reed-Solomon",
            )
            .to_string(),
        );
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        let pw_opt = if self.inspect_password.is_empty() {
            None
        } else {
            Some(self.inspect_password.clone())
        };
        thread::spawn(move || {
            let res = repair_and_verify_with_password(&damaged, &repaired, pw_opt.as_deref())
                .map(|(shards, main_len, files)| {
                    if files == 0 {
                        if lang == Lang::ZhTw {
                            format!(
                                "已修復 {shards} 個分片（{}）；此檔已加密，請至檢視頁輸入密碼重驗",
                                fmt_bytes(main_len)
                            )
                        } else {
                            format!(
                                "Repaired {shards} shard(s) ({}); encrypted archive — verify with password on Inspect page",
                                fmt_bytes(main_len)
                            )
                        }
                    } else if lang == Lang::ZhTw {
                        format!(
                            "已修復 {shards} 個分片並通過 {files} 個檔案完整性驗證（{}）",
                            fmt_bytes(main_len)
                        )
                    } else {
                        format!(
                            "Repaired {shards} shard(s) and verified {files} file(s) ({})",
                            fmt_bytes(main_len)
                        )
                    }
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::RepairDone(res));
        });
    }

    fn draw_pack_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        let l = self.lang;
        ui.label(RichText::new(l.t("壓縮檔案", "Pack files")).font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new(l.t("建立無損 .xce 封存檔，自動為每種檔案分派最強壓縮引擎。", "Create a lossless .xce archive with adaptive multi-engine compression.")).size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        // Card 1: Sources
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("檔案與資料夾", "Files & folders")).size(14.0).color(p.text_primary));
                    let sub = if self.pack_inputs.is_empty() {
                        l.t("可直接拖拉檔案或資料夾進視窗，或點右側按鈕瀏覽。", "Drag and drop items into this window, or browse.").to_string()
                    } else if l == Lang::ZhTw {
                        format!("已選擇 {} 個項目", self.pack_inputs.len())
                    } else {
                        format!("{} item(s) selected", self.pack_inputs.len())
                    };
                    ui.label(RichText::new(sub).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.pack_inputs.is_empty()
                        && secondary_button(ui, p, !self.is_busy(), l.t("清除", "Clear"))
                    {
                        self.pack_inputs.clear();
                        self.pack_output = None;
                        self.pack_result = None;
                    }
                    if secondary_button(ui, p, !self.is_busy(), l.t("新增資料夾", "Add folder")) {
                        if let Some(dir) = FileDialog::new().set_title(l.t("XCE - 選擇要壓縮的資料夾", "XCE - Select Folder")).pick_folder() {
                            if !self.pack_inputs.contains(&dir) {
                                self.pack_inputs.push(dir);
                            }
                            self.suggest_pack_output();
                        }
                    }
                    if secondary_button(ui, p, !self.is_busy(), l.t("新增檔案", "Add files")) {
                        if let Some(files) = FileDialog::new().set_title(l.t("XCE - 選擇要壓縮的檔案", "XCE - Select File(s)")).pick_files() {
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
                    ui.label(RichText::new(l.t("輸出封存檔", "Output archive")).size(14.0).color(p.text_primary));
                    let path_txt = self
                        .pack_output
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| l.t("尚未選擇", "Not chosen yet").to_string());
                    ui.label(RichText::new(path_txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), l.t("另存新檔...", "Save as...")) {
                        let def_name = self
                            .pack_output
                            .as_ref()
                            .and_then(|x| x.file_name())
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| format!("archive.{DEFAULT_EXT}"));
                        if let Some(mut out) = FileDialog::new()
                            .set_title(l.t("XCE - 選擇封存檔儲存位置", "XCE - Save Archive As"))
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
            ui.label(RichText::new(l.t("壓縮強度", "Compression strength")).size(14.0).color(p.text_primary));
            ui.label(RichText::new(l.t("越左越快、越右體積越小（Ultra 支援多區塊並行，Max 自動迭代到極限點停止）。", "Weaker modes are faster; Ultra runs multi-chunk parallel LZMA2/BCJ2; Max iterates until convergence.")).size(12.0).color(p.text_secondary));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (m, zh, en) in [
                    (Mode::Fast, "極速 Fast", "Fast"),
                    (Mode::Balanced, "平衡 Balanced", "Balanced"),
                    (Mode::Extreme, "極限 Extreme", "Extreme"),
                    (Mode::Ultra, "超極限 Ultra", "Ultra"),
                    (Mode::Max, "終極 Max", "Max"),
                ] {
                    let sel = self.pack_mode == m;
                    let fill = if sel { p.accent } else { p.subtle_bg };
                    let fg = if sel { p.accent_text } else { p.text_primary };
                    let stroke = if sel { Stroke::NONE } else { Stroke::new(1.0, p.card_stroke) };
                    let btn = egui::Button::new(RichText::new(l.t(zh, en)).size(13.0).color(fg))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(5))
                        .min_size(Vec2::new(92.0, 30.0));
                    if ui.add_enabled(!self.is_busy(), btn).clicked() {
                        self.pack_mode = m;
                    }
                }
            });
            if self.pack_mode == Mode::Max {
                ui.add_space(8.0);
                let busy = self.is_busy();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(l.t("時間預算（0 秒 = 自動壓到極限點停止）：", "Max time budget (0 = auto-stop at limit):"))
                            .size(12.5)
                            .color(p.text_secondary),
                    );
                    fluent_slider(
                        ui,
                        p,
                        &mut self.pack_time_budget,
                        3600,
                        " s",
                        220.0,
                        !busy,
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
                    ui.label(RichText::new(l.t("Solid 跨檔合併壓縮", "Solid cross-file compression")).size(14.0).color(p.text_primary));
                    ui.label(RichText::new(l.t("依類型與副檔名排序合併小檔共用字典，專案資料夾更省空間。", "Group and sort similar files into shared compression blocks.")).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let st = if self.pack_solid { l.t("開", "On") } else { l.t("關", "Off") };
                    ui.label(RichText::new(st).size(12.5).color(p.text_secondary));
                    fluent_toggle(ui, p, &mut self.pack_solid, !busy);
                });
            });
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("FastCDC 內容去重", "FastCDC deduplication")).size(14.0).color(p.text_primary));
                    ui.label(RichText::new(l.t("跨檔案偵測完全相同的資料區塊，重複內容只存一次。", "Store identical content chunks only once across files.")).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let st = if self.pack_dedup { l.t("開", "On") } else { l.t("關", "Off") };
                    ui.label(RichText::new(st).size(12.5).color(p.text_secondary));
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
                    ui.label(RichText::new(l.t("Reed-Solomon 防壞檔恢復記錄", "Reed-Solomon recovery record")).size(14.0).color(p.text_primary));
                    ui.label(RichText::new(l.t("於檔尾附掛修復校驗資料，未來損壞可用修復頁救回（0% = 關閉）。", "Adds parity data to repair corrupted bytes later (0% = off).")).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut rec = self.pack_recovery as u64;
                    if fluent_slider(ui, p, &mut rec, 50, "%", 180.0, !self.is_busy()).changed() {
                        self.pack_recovery = rec as u8;
                    }
                });
            });
        });
        ui.add_space(6.0);

        // Card 6: Encryption vault
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let busy = self.is_busy();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(l.t(
                            "密碼保護保險箱（XChaCha20-Poly1305 + Argon2id）",
                            "Encrypted vault (XChaCha20-Poly1305 + Argon2id)",
                        ))
                        .size(14.0)
                        .color(p.text_primary),
                    );
                    ui.label(
                        RichText::new(l.t(
                            "同步加密檔案內容與完整檔名清單，無密碼無法窺探檔案數量或內容。",
                            "Encrypts all payloads and the entire filename index; hides file count and metadata.",
                        ))
                        .size(12.0)
                        .color(p.text_secondary),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let st = if self.pack_encrypt { l.t("開", "On") } else { l.t("關", "Off") };
                    ui.label(RichText::new(st).size(12.5).color(p.text_secondary));
                    fluent_toggle(ui, p, &mut self.pack_encrypt, !busy);
                });
            });
            if self.pack_encrypt {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(l.t("密碼：", "Password:")).size(12.5).color(p.text_secondary));
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.pack_password)
                            .password(true)
                            .desired_width(180.0),
                    );
                    ui.add_space(12.0);
                    ui.label(RichText::new(l.t("確認密碼：", "Confirm:")).size(12.5).color(p.text_secondary));
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.pack_password_confirm)
                            .password(true)
                            .desired_width(180.0),
                    );
                });
            }
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let can_run = !self.is_busy() && !self.pack_inputs.is_empty() && self.pack_output.is_some();
            if accent_button(ui, p, can_run, l.t("開始壓縮", "Compress"), 132.0) {
                self.start_pack();
            }
            if let Some(res) = &self.pack_result {
                if secondary_button(ui, p, true, l.t("在檔案總管中顯示", "Show in Explorer")) {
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
                let mode_txt = mode_display_label(res.mode, l);
                let summary = if l == Lang::ZhTw {
                    format!(
                        "[{mode_txt}] {}  ->  {}（壓縮率 {ratio:.2}%，資料 {}）  |  {:.2} 秒  |  贏家策略：{}",
                        fmt_bytes(res.raw_bytes),
                        fmt_bytes(res.archive_bytes),
                        fmt_bytes(res.comp_bytes),
                        res.elapsed,
                        res.codecs
                    )
                } else {
                    format!(
                        "[{mode_txt}] {}  ->  {} ({ratio:.2}%, payload {})  |  {:.2} s  |  Winner: {}",
                        fmt_bytes(res.raw_bytes),
                        fmt_bytes(res.archive_bytes),
                        fmt_bytes(res.comp_bytes),
                        res.elapsed,
                        res.codecs
                    )
                };
                ui.label(RichText::new(summary).size(13.0).color(p.text_primary));
                if res.solid_blocks > 0 {
                    let msg = if l == Lang::ZhTw {
                        format!("Solid 已將 {} 個檔案合併至 {} 個共用區塊", res.solid_files, res.solid_blocks)
                    } else {
                        format!("Solid merged {} file(s) into {} shared block(s)", res.solid_files, res.solid_blocks)
                    };
                    ui.label(RichText::new(msg).size(12.0).color(p.text_secondary));
                }
                if res.dedup_chunks > 0 {
                    let msg = if l == Lang::ZhTw {
                        format!("FastCDC 去重命中 {} 個區塊，額外省下 {}", res.dedup_chunks, fmt_bytes(res.dedup_saved))
                    } else {
                        format!("Saved {} from {} duplicate chunk(s)", fmt_bytes(res.dedup_saved), res.dedup_chunks)
                    };
                    ui.label(RichText::new(msg).size(12.0).color(p.text_secondary));
                }
                if res.recovery_pct > 0 {
                    let msg = if l == Lang::ZhTw {
                        format!("已附掛 Reed-Solomon 約 {}% 恢復記錄（REC!）", res.recovery_pct)
                    } else {
                        format!("Reed-Solomon ~{}% recovery record attached (REC!)", res.recovery_pct)
                    };
                    ui.label(RichText::new(msg).size(12.0).color(p.text_secondary));
                }
            });
        }
    }

    fn draw_unpack_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        let l = self.lang;
        ui.label(RichText::new(l.t("解壓縮封存檔", "Unpack archive")).font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new(l.t("解壓 .xce 或主流封存格式（.zip / .7z / .tar.gz / .tar.zst / .tar.xz / .rar）。", "Extract .xce or .zip / .7z / .tar.gz / .tar.zst / .tar.xz / .rar archives.")).size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("封存檔", "Archive file")).size(14.0).color(p.text_primary));
                    let txt = self
                        .unpack_archive
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| l.t("拖拉 .xce / .zip / .7z / .tar.* 檔案到此處或點瀏覽。", "Drop an archive file here or browse.").to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), l.t("瀏覽...", "Browse...")) {
                        if let Some(f) = FileDialog::new()
                            .set_title(l.t("XCE - 選擇封存檔", "XCE - Select Archive"))
                            .add_filter(
                                "Supported Archives",
                                &[DEFAULT_EXT, "zip", "7z", "tar", "gz", "tgz", "zst", "xz", "rar"],
                            )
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
                ui.label(RichText::new(l.t("解密密碼（若封存檔有加密）：", "Password (if encrypted):")).size(13.0).color(p.text_secondary));
                ui.add_enabled(
                    !self.is_busy(),
                    egui::TextEdit::singleline(&mut self.unpack_password)
                        .password(true)
                        .desired_width(220.0),
                );
            });
        });
        ui.add_space(6.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("解壓目標資料夾", "Destination folder")).size(14.0).color(p.text_primary));
                    let txt = self
                        .unpack_dir
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| l.t("尚未選擇", "Not chosen yet").to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), l.t("選擇資料夾", "Choose folder")) {
                        if let Some(d) = FileDialog::new().set_title(l.t("XCE - 選擇解壓目標資料夾", "XCE - Destination")).pick_folder() {
                            self.unpack_dir = Some(d);
                        }
                    }
                });
            });
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let can_run = !self.is_busy() && self.unpack_archive.is_some() && self.unpack_dir.is_some();
            if accent_button(ui, p, can_run, l.t("開始解壓", "Extract"), 132.0) {
                self.start_unpack();
            }
            if let Some(path) = &self.last_reveal_path {
                if self.banner.as_ref().map(|(ok, _)| *ok).unwrap_or(false)
                    && secondary_button(ui, p, true, l.t("開啟資料夾", "Open folder"))
                {
                    open_in_file_manager(path);
                }
            }
        });
    }

    fn draw_inspect_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        let l = self.lang;
        ui.label(RichText::new(l.t("檢視與驗證", "Inspect & verify")).font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new(l.t("查看封存內容、各檔採用演算法，並執行完整 BLAKE3 完整性檢查。", "View contents, codecs used, and verify full BLAKE3 integrity.")).size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("封存檔", "Archive file")).size(14.0).color(p.text_primary));
                    let txt = self
                        .inspect_archive
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| l.t("拖拉 .xce 檔案到此處或點瀏覽。", "Drop an .xce file here or browse.").to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if accent_button(
                        ui,
                        p,
                        !self.is_busy() && self.inspect_archive.is_some(),
                        l.t("驗證完整性", "Verify"),
                        102.0,
                    ) {
                        self.start_verify();
                    }
                    if secondary_button(ui, p, !self.is_busy(), l.t("瀏覽...", "Browse...")) {
                        if let Some(f) = FileDialog::new()
                            .set_title(l.t("XCE - 選擇要檢視的封存檔", "XCE - Inspect Archive"))
                            .add_filter(
                                "Supported Archives",
                                &[DEFAULT_EXT, "zip", "7z", "tar", "gz", "tgz", "zst", "xz", "rar"],
                            )
                            .add_filter("All Files", &["*"])
                            .pick_file()
                        {
                            self.load_inspect_archive(f);
                        }
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(l.t("密碼（選填）：", "Password (optional):")).size(12.5).color(p.text_secondary));
                ui.add_enabled(
                    !self.is_busy(),
                    egui::TextEdit::singleline(&mut self.inspect_password)
                        .password(true)
                        .desired_width(190.0),
                );
                if secondary_button(
                    ui,
                    p,
                    !self.is_busy() && self.inspect_archive.is_some(),
                    l.t("解鎖 / 重新載入", "Unlock / Reload"),
                ) {
                    if let Some(p_arch) = self.inspect_archive.clone() {
                        self.load_inspect_archive(p_arch);
                    }
                }
            });
        });

        if let Some((fmt_label, f_entries)) = &self.inspect_foreign {
            ui.add_space(8.0);
            win11_card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let meta = if l == Lang::ZhTw {
                    format!("格式：{fmt_label}  |  共 {} 個檔案", f_entries.len())
                } else {
                    format!("Format: {fmt_label}  |  {} file(s)", f_entries.len())
                };
                ui.label(RichText::new(meta).size(12.0).color(p.text_secondary));
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    egui::Grid::new("win11_foreign_grid").striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                        ui.label(RichText::new(l.t("狀態", "State")).size(12.5).color(p.text_secondary));
                        ui.label(RichText::new(l.t("原始大小", "Original")).size(12.5).color(p.text_secondary));
                        ui.label(RichText::new(l.t("壓後大小", "Stored")).size(12.5).color(p.text_secondary));
                        ui.label(RichText::new(l.t("路徑", "Path")).size(12.5).color(p.text_secondary));
                        ui.end_row();
                        for e in f_entries {
                            ui.label(
                                RichText::new(if e.encrypted {
                                    l.t("已加密", "encrypted")
                                } else {
                                    l.t("一般", "plain")
                                })
                                .color(if e.encrypted { p.accent } else { p.text_secondary }),
                            );
                            ui.label(fmt_bytes(e.orig_size));
                            ui.label(fmt_bytes(e.comp_size));
                            ui.label(&e.rel_path);
                            ui.end_row();
                        }
                    });
                });
            });
        }

        if let Some(index) = &self.inspect_index {
            ui.add_space(8.0);
            win11_card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let meta = if l == Lang::ZhTw {
                    format!("共 {} 個檔案  |  {}", index.entries.len(), index.created_with)
                } else {
                    format!("{} file(s)  |  {}", index.entries.len(), index.created_with)
                };
                ui.label(RichText::new(meta).size(12.0).color(p.text_secondary));
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    egui::Grid::new("win11_grid").striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                        ui.label(RichText::new(l.t("策略", "Codec")).size(12.5).color(p.text_secondary));
                        ui.label(RichText::new(l.t("原始大小", "Original")).size(12.5).color(p.text_secondary));
                        ui.label(RichText::new(l.t("壓後大小", "Stored")).size(12.5).color(p.text_secondary));
                        ui.label(RichText::new(l.t("壓縮率", "Ratio")).size(12.5).color(p.text_secondary));
                        ui.label(RichText::new(l.t("路徑", "Path")).size(12.5).color(p.text_secondary));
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
        let l = self.lang;
        ui.label(RichText::new(l.t("修復損壞封存檔", "Repair archive")).font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new(l.t("透過內建 Reed-Solomon REC! 恢復記錄數學重建損壞區塊並自動重驗。", "Reconstruct corrupted shards from an embedded Reed-Solomon REC! record.")).size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("損壞的封存檔", "Damaged archive")).size(14.0).color(p.text_primary));
                    let txt = self
                        .repair_input
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| l.t("請選擇損壞的 .xce 檔案。", "Select a corrupted .xce file.").to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), l.t("瀏覽...", "Browse...")) {
                        if let Some(f) = FileDialog::new()
                            .set_title(l.t("XCE - 選擇損壞的封存檔", "XCE - Select Damaged Archive"))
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
                    ui.label(RichText::new(l.t("儲存修復後封存檔", "Save repaired archive")).size(14.0).color(p.text_primary));
                    let txt = self
                        .repair_output
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| l.t("尚未選擇", "Not chosen yet").to_string());
                    ui.label(RichText::new(txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, !self.is_busy(), l.t("另存新檔...", "Save as...")) {
                        if let Some(mut out) = FileDialog::new()
                            .set_title(l.t("XCE - 儲存修復後封存檔", "XCE - Save Repaired Archive"))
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
            if accent_button(ui, p, can_run, l.t("開始修復", "Repair"), 132.0) {
                self.start_repair();
            }
            if let Some(path) = &self.last_reveal_path {
                if self.banner.as_ref().map(|(ok, _)| *ok).unwrap_or(false)
                    && secondary_button(ui, p, true, l.t("在檔案總管中顯示", "Show in Explorer"))
                {
                    open_in_file_manager(path);
                }
            }
        });
    }

    fn draw_settings_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        let l = self.lang;
        ui.label(RichText::new(l.t("設定", "Settings")).font(FontId::proportional(24.0)).color(p.text_primary));
        ui.label(RichText::new(l.t("語言偏好、Windows 全域 .xce 關聯與檔案總管整合（免系統管理員權限）。", "Language, Windows global .xce association and Explorer integration (no admin required).")).size(13.0).color(p.text_secondary));
        ui.add_space(12.0);

        // 語言卡片
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("介面語言", "Display language")).size(14.0).color(p.text_primary));
                    ui.label(RichText::new(l.t("可隨時切換繁體中文或英文（自動記住偏好）。", "Switch between Traditional Chinese and English anytime.")).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let next_label = if l == Lang::ZhTw { "English" } else { "繁體中文" };
                    if secondary_button(ui, p, true, next_label) {
                        self.lang.toggle();
                    }
                });
            });
        });
        ui.add_space(6.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let state_text = if !self.assoc_status.supported {
                l.t("僅支援 Windows", "Windows only").to_string()
            } else if self.assoc_status.registered {
                l.t("已註冊（HKCU）", "Registered (HKCU)").to_string()
            } else {
                l.t("尚未註冊", "Not registered").to_string()
            };
            let path_state = if self.assoc_status.in_user_path {
                l.t("已加入", "Yes")
            } else {
                l.t("未加入", "No")
            };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t(".xce 全域檔案關聯", ".xce global file association")).size(14.0).color(p.text_primary));
                    let status_line = if l == Lang::ZhTw {
                        format!("狀態：{state_text}  |  使用者 PATH：{path_state}")
                    } else {
                        format!("Status: {state_text}  |  User PATH: {path_state}")
                    };
                    ui.label(RichText::new(status_line).size(12.0).color(p.text_secondary));
                });
            });
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("右鍵選單「Compress with XCE」", "Explorer right-click \"Compress with XCE\"")).size(13.5).color(p.text_primary));
                    ui.label(RichText::new(l.t("在所有檔案與資料夾的右鍵選單加入快速壓縮項目。", "Adds context menu entry on all files and folders.")).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    fluent_toggle(ui, p, &mut self.assoc_context_menu, self.assoc_status.supported);
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l.t("將 xce 目錄加入使用者 PATH", "Add `xce` directory to user PATH")).size(13.5).color(p.text_primary));
                    ui.label(RichText::new(l.t("開新終端機即可直接執行 `xce` 指令。", "Use `xce` directly in any new terminal window.")).size(12.0).color(p.text_secondary));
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
                    l.t("註冊 .xce", "Register .xce"),
                    140.0,
                ) {
                    match assoc::install(self.assoc_context_menu, self.assoc_add_path) {
                        Ok(msg) => {
                            self.assoc_status = assoc::status();
                            let out_msg = if l == Lang::ZhTw {
                                "已註冊 Windows 全域 .xce 檔案關聯（HKCU，免系統管理員權限）。".to_string()
                            } else {
                                msg
                            };
                            self.banner = Some((true, out_msg));
                        }
                        Err(e) => self.banner = Some((false, format!("{e:#}"))),
                    }
                }
                if secondary_button(ui, p, self.assoc_status.supported, l.t("移除關聯", "Remove association")) {
                    match assoc::remove() {
                        Ok(msg) => {
                            self.assoc_status = assoc::status();
                            let out_msg = if l == Lang::ZhTw {
                                "已移除 Windows .xce 檔案關聯與右鍵選單項目。".to_string()
                            } else {
                                msg
                            };
                            self.banner = Some((true, out_msg));
                        }
                        Err(e) => self.banner = Some((false, format!("{e:#}"))),
                    }
                }
            });
        });

        ui.add_space(8.0);
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(l.t("App Freezer — LRU 智慧快取設定", "App Freezer — LRU Cache Settings"))
                    .size(14.0)
                    .color(p.text_primary),
            );
            ui.label(
                RichText::new(l.t(
                    "保留最近常開的 App 快取以實現秒開，超過容量或天數自動回收（絕不刪除 Overlay 存檔）。",
                    "Keep frequently launched app caches warm; auto-prune oldest unlocked caches (overlay saves are never deleted).",
                ))
                .size(12.0)
                .color(p.text_secondary),
            );
            ui.add_space(8.0);
            let mut max_gb = (self.cache_cfg.max_cache_bytes / 1_000_000_000).clamp(1, 20);
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(l.t("最大快取容量：", "Max cache size:"))
                        .size(12.5)
                        .color(p.text_secondary),
                );
                if fluent_slider(ui, p, &mut max_gb, 20, " GB", 200.0, true).changed() {
                    self.cache_cfg.max_cache_bytes = max_gb.max(1) * 1_000_000_000;
                    changed = true;
                }
            });
            ui.add_space(6.0);
            let mut max_days = self.cache_cfg.max_age_days.clamp(1, 90);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(l.t("快取保留天數：", "Max idle age:"))
                        .size(12.5)
                        .color(p.text_secondary),
                );
                if fluent_slider(ui, p, &mut max_days, 90, l.t(" 天", " d"), 200.0, true).changed() {
                    self.cache_cfg.max_age_days = max_days.max(1);
                    changed = true;
                }
            });
            if changed {
                let _ = save_cache_config(&self.app_paths, &self.cache_cfg);
                self.cache_info = cache_status(&self.app_paths);
            }
        });
    }

    fn refresh_apps(&mut self) {
        self.apps_list = load_registry(&self.app_paths);
        self.cache_cfg = load_cache_config(&self.app_paths);
        self.cache_info = cache_status(&self.app_paths);
    }

    fn set_freeze_dir(&mut self, dir: PathBuf) {
        let name = dir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "App".to_string());
        let parent = dir
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        self.freeze_exes = scan_candidate_exes(&dir);
        self.freeze_exe_idx = 0;
        self.freeze_name = name.clone();
        self.freeze_out = Some(parent.join(format!("{name}.{DEFAULT_EXT}")));
        self.freeze_dir = Some(dir);
    }

    fn start_freeze(&mut self) {
        let Some(app_dir) = self.freeze_dir.clone() else {
            return;
        };
        let Some(out_path) = self.freeze_out.clone() else {
            return;
        };
        let Some(entry_rel) = self.freeze_exes.get(self.freeze_exe_idx).cloned() else {
            return;
        };
        let paths = self.app_paths.clone();
        let name = if self.freeze_name.trim().is_empty() {
            None
        } else {
            Some(self.freeze_name.trim().to_string())
        };
        let mode = self.freeze_mode;
        let overlay_save = self.freeze_overlay;
        let create_shortcut_in = if self.freeze_shortcut {
            desktop_dir()
        } else {
            None
        };
        let lang = self.lang;
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some(
            lang.t(
                "正在冷凍打包 App 並建立應用庫紀錄",
                "Freezing portable app into .xce archive",
            )
            .to_string(),
        );
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = freeze_app(
                &paths,
                &app_dir,
                &out_path,
                FreezeOptions {
                    name,
                    entry_exe_rel: entry_rel,
                    default_args: Vec::new(),
                    mode,
                    solid: true,
                    overlay_save,
                    create_shortcut_in,
                    show_progress: false,
                },
            )
            .map(|rec| {
                let ratio = if rec.raw_bytes == 0 {
                    100.0
                } else {
                    rec.archive_bytes as f64 / rec.raw_bytes as f64 * 100.0
                };
                if lang == Lang::ZhTw {
                    format!(
                        "已冷凍「{}」：{} -> {}（{ratio:.2}%）{}",
                        rec.name,
                        fmt_bytes(rec.raw_bytes),
                        fmt_bytes(rec.archive_bytes),
                        if rec.shortcut_path.is_some() {
                            "，並已建立桌面捷徑"
                        } else {
                            ""
                        }
                    )
                } else {
                    format!(
                        "Frozen \"{}\": {} -> {} ({ratio:.2}%){}",
                        rec.name,
                        fmt_bytes(rec.raw_bytes),
                        fmt_bytes(rec.archive_bytes),
                        if rec.shortcut_path.is_some() {
                            " + Desktop shortcut"
                        } else {
                            ""
                        }
                    )
                }
            })
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::FreezeDone(res));
        });
    }

    fn start_launch_app(&mut self, rec: AppRecord) {
        let paths = self.app_paths.clone();
        let archive = rec.archive_path.clone();
        let name = rec.name.clone();
        let lang = self.lang;
        let (tx, rx) = mpsc::channel();
        self.busy_label = Some(if lang == Lang::ZhTw {
            format!("正在解壓／啟動「{name}」...")
        } else {
            format!("Unpacking / running \"{name}\"...")
        });
        self.busy_started = Some(Instant::now());
        self.banner = None;
        self.rx = Some(rx);

        thread::spawn(move || {
            let res = run_app(&paths, &archive, &[], false, false)
                .map(|(code, warm)| {
                    if lang == Lang::ZhTw {
                        format!(
                            "「{name}」已結束（代碼 {code}，{}啟動，存檔已同步）",
                            if warm { "熱快取秒開" } else { "冷解壓" }
                        )
                    } else {
                        format!(
                            "\"{name}\" exited (code {code}, {} launch, overlay synced)",
                            if warm { "warm" } else { "cold" }
                        )
                    }
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(WorkerEvent::LaunchDone(res));
        });
    }

    fn draw_apps_page(&mut self, ui: &mut egui::Ui, p: FluentPalette) {
        let l = self.lang;
        ui.label(
            RichText::new(l.t("應用庫（App Freezer）", "App Library (Freezer)"))
                .font(FontId::proportional(24.0))
                .color(p.text_primary),
        );
        ui.label(
            RichText::new(l.t(
                "把中小型免安裝 App 冷凍壓縮，點擊即解壓啟動，搭配 LRU 快取與 Overlay 差異存檔保護。",
                "Freeze portable apps into compact .xce archives; click to unpack & launch with LRU cache and overlay saves.",
            ))
            .size(13.0)
            .color(p.text_secondary),
        );
        ui.add_space(12.0);

        // 總覽與快取條
        let total_raw: u64 = self.apps_list.iter().map(|a| a.raw_bytes).sum();
        let total_arch: u64 = self.apps_list.iter().map(|a| a.archive_bytes).sum();
        let saved = total_raw.saturating_sub(total_arch);
        let max_b = self.cache_info.max_cache_bytes.max(1);
        let cache_pct = (self.cache_info.total_bytes as f32 / max_b as f32).clamp(0.0, 1.0);

        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let stat = if l == Lang::ZhTw {
                        format!(
                            "已冷凍 {} 個 App  ·  累積節省 {}（{} → {}）",
                            self.apps_list.len(),
                            fmt_bytes(saved),
                            fmt_bytes(total_raw),
                            fmt_bytes(total_arch)
                        )
                    } else {
                        format!(
                            "{} frozen app(s)  ·  Saved {} ({} → {})",
                            self.apps_list.len(),
                            fmt_bytes(saved),
                            fmt_bytes(total_raw),
                            fmt_bytes(total_arch)
                        )
                    };
                    ui.label(RichText::new(stat).size(13.5).color(p.text_primary));
                    let cache_line = if l == Lang::ZhTw {
                        format!(
                            "LRU 快取：{} / {}（{} 個熱快取 · 保留 {} 天）",
                            fmt_bytes(self.cache_info.total_bytes),
                            fmt_bytes(self.cache_info.max_cache_bytes),
                            self.cache_info.cached_apps,
                            self.cache_info.max_age_days
                        )
                    } else {
                        format!(
                            "LRU Cache: {} / {} ({} cached · {} day retention)",
                            fmt_bytes(self.cache_info.total_bytes),
                            fmt_bytes(self.cache_info.max_cache_bytes),
                            self.cache_info.cached_apps,
                            self.cache_info.max_age_days
                        )
                    };
                    ui.label(RichText::new(cache_line).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(
                        ui,
                        p,
                        !self.is_busy(),
                        l.t("立即 LRU 清理", "Prune LRU"),
                    ) {
                        match evict_lru_cache(&self.app_paths, &self.cache_cfg, None) {
                            Ok((cnt, freed)) => {
                                self.cache_info = cache_status(&self.app_paths);
                                let msg = if l == Lang::ZhTw {
                                    format!("LRU 清理完成：已回收 {cnt} 個快取，釋放 {}", fmt_bytes(freed))
                                } else {
                                    format!("Pruned {cnt} cache(s), freed {}", fmt_bytes(freed))
                                };
                                self.banner = Some((true, msg));
                            }
                            Err(e) => self.banner = Some((false, format!("{e:#}"))),
                        }
                    }
                    if secondary_button(ui, p, true, l.t("重新整理", "Refresh")) {
                        self.refresh_apps();
                    }
                });
            });
            ui.add_space(6.0);
            let bar_rect = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover()).0;
            ui.painter().rect_filled(bar_rect, CornerRadius::same(3), p.subtle_bg);
            if cache_pct > 0.0 {
                let fill = Rect::from_min_max(
                    bar_rect.min,
                    egui::pos2(bar_rect.left() + bar_rect.width() * cache_pct, bar_rect.bottom()),
                );
                ui.painter().rect_filled(fill, CornerRadius::same(3), p.accent);
            }
        });
        ui.add_space(8.0);

        // 冷凍新 App 卡片
        win11_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(l.t("冷凍新 App 資料夾", "Freeze a portable app folder"))
                            .size(14.0)
                            .color(p.text_primary),
                    );
                    let dir_txt = self
                        .freeze_dir
                        .as_ref()
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|| {
                            l.t(
                                "拖拉可攜式 App 資料夾進來，或點右側按鈕選擇。",
                                "Drop a portable app folder here or browse.",
                            )
                            .to_string()
                        });
                    ui.label(RichText::new(dir_txt).size(12.0).color(p.text_secondary));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(
                        ui,
                        p,
                        !self.is_busy(),
                        l.t("選擇 App 資料夾", "Pick app folder"),
                    ) {
                        if let Some(dir) = FileDialog::new()
                            .set_title(l.t("XCE - 選擇要冷凍的 App 資料夾", "XCE - Select App Folder"))
                            .pick_folder()
                        {
                            self.set_freeze_dir(dir);
                        }
                    }
                });
            });

            if self.freeze_dir.is_some() {
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(l.t("顯示名稱：", "Name:")).size(12.5).color(p.text_secondary));
                    ui.add_enabled(
                        !self.is_busy(),
                        egui::TextEdit::singleline(&mut self.freeze_name).desired_width(180.0),
                    );
                    ui.add_space(12.0);
                    ui.label(RichText::new(l.t("入口程式：", "Entry:")).size(12.5).color(p.text_secondary));
                    if self.freeze_exes.is_empty() {
                        ui.label(
                            RichText::new(l.t("未偵測到執行檔", "No executable found"))
                                .size(12.5)
                                .color(p.err_fg),
                        );
                    } else {
                        let cur = self
                            .freeze_exes
                            .get(self.freeze_exe_idx)
                            .cloned()
                            .unwrap_or_default();
                        egui::ComboBox::from_id_salt("freeze_exe_combo")
                            .selected_text(cur)
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                for (idx, item) in self.freeze_exes.iter().enumerate() {
                                    ui.selectable_value(&mut self.freeze_exe_idx, idx, item);
                                }
                            });
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(l.t("壓縮模式：", "Mode:")).size(12.5).color(p.text_secondary));
                    for m in [Mode::Balanced, Mode::Ultra] {
                        let sel = self.freeze_mode == m;
                        let btn = egui::Button::new(
                            RichText::new(mode_display_label(m, l))
                                .size(12.5)
                                .color(if sel { p.accent_text } else { p.text_primary }),
                        )
                        .fill(if sel { p.accent } else { p.subtle_bg })
                        .stroke(if sel {
                            Stroke::NONE
                        } else {
                            Stroke::new(1.0, p.card_stroke)
                        })
                        .corner_radius(CornerRadius::same(5))
                        .min_size(Vec2::new(98.0, 26.0));
                        if ui.add_enabled(!self.is_busy(), btn).clicked() {
                            self.freeze_mode = m;
                        }
                    }
                    let busy = self.is_busy();
                    ui.add_space(16.0);
                    ui.label(RichText::new(l.t("Overlay 存檔保護", "Overlay saves")).size(12.5).color(p.text_secondary));
                    fluent_toggle(ui, p, &mut self.freeze_overlay, !busy);
                    #[cfg(target_os = "windows")]
                    {
                        ui.add_space(12.0);
                        ui.label(RichText::new(l.t("建立桌面捷徑", "Desktop shortcut")).size(12.5).color(p.text_secondary));
                        fluent_toggle(ui, p, &mut self.freeze_shortcut, !busy);
                    }
                });
                ui.add_space(10.0);
                let can_freeze = !self.is_busy()
                    && self.freeze_out.is_some()
                    && !self.freeze_exes.is_empty();
                ui.horizontal(|ui| {
                    if accent_button(ui, p, can_freeze, l.t("開始冷凍", "Freeze App"), 126.0) {
                        self.start_freeze();
                    }
                    if let Some(out) = &self.freeze_out {
                        ui.label(
                            RichText::new(format!("→ {}", out.display()))
                                .size(11.5)
                                .color(p.text_secondary),
                        );
                    }
                });
            }
        });
        ui.add_space(10.0);

        // App 清單
        let snapshot = self.apps_list.clone();
        if snapshot.is_empty() {
            win11_card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(l.t(
                        "目前還沒有冷凍任何 App。選一個免安裝工具資料夾試試看吧！",
                        "No frozen apps yet. Pick a portable app folder above to freeze your first one!",
                    ))
                    .size(13.0)
                    .color(p.text_secondary),
                );
            });
        } else {
            for rec in snapshot {
                let st = app_runtime_state(&self.app_paths, &rec.id);
                let has_ov = has_overlay_data(&self.app_paths, &rec.id);
                let ratio = if rec.raw_bytes == 0 {
                    100.0
                } else {
                    rec.archive_bytes as f64 / rec.raw_bytes as f64 * 100.0
                };
                win11_card(p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&rec.name).size(15.0).color(p.text_primary));
                                let (badge, fg, bg) = match st {
                                    AppRuntimeState::Running => (l.t("執行中", "Running"), p.accent, p.subtle_bg),
                                    AppRuntimeState::Cached => (l.t("熱快取 秒開", "Warm cache"), p.ok_fg, p.ok_bg),
                                    AppRuntimeState::Frozen => (l.t("冷凍中", "Frozen"), p.text_secondary, p.subtle_bg),
                                };
                                egui::Frame::new()
                                    .fill(bg)
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(badge).size(11.0).color(fg));
                                    });
                                if has_ov {
                                    egui::Frame::new()
                                        .fill(p.subtle_bg)
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(Margin::symmetric(6, 2))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(l.t("有存檔", "Overlay"))
                                                    .size(11.0)
                                                    .color(p.accent),
                                            );
                                        });
                                }
                            });
                            ui.label(
                                RichText::new(format!(
                                    "{} → {} ({ratio:.1}%)  ·  {}",
                                    fmt_bytes(rec.raw_bytes),
                                    fmt_bytes(rec.archive_bytes),
                                    rec.archive_path.display()
                                ))
                                .size(11.5)
                                .color(p.text_secondary),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, p, !self.is_busy(), l.t("移除", "Remove")) {
                                let _ = remove_registry_entry(&self.app_paths, &rec.id);
                                self.refresh_apps();
                            }
                            if st == AppRuntimeState::Cached
                                && secondary_button(ui, p, !self.is_busy(), l.t("回收快取", "Free cache"))
                            {
                                match clear_app_cache(&self.app_paths, &rec.id) {
                                    Ok(_) => self.refresh_apps(),
                                    Err(e) => self.banner = Some((false, format!("{e:#}"))),
                                }
                            }
                            #[cfg(target_os = "windows")]
                            if secondary_button(ui, p, true, l.t("建立捷徑", "Shortcut")) {
                                if let Some(d) = desktop_dir() {
                                    match create_shortcut(&rec.archive_path, &rec.name, &d) {
                                        Ok(p_lnk) => {
                                            let msg = if l == Lang::ZhTw {
                                                format!("已建立桌面捷徑：{}", p_lnk.display())
                                            } else {
                                                format!("Shortcut created: {}", p_lnk.display())
                                            };
                                            self.banner = Some((true, msg));
                                        }
                                        Err(e) => self.banner = Some((false, format!("{e:#}"))),
                                    }
                                }
                            }
                            if accent_button(ui, p, !self.is_busy(), l.t("啟動", "Launch"), 76.0) {
                                self.start_launch_app(rec);
                            }
                        });
                    });
                });
                ui.add_space(6.0);
            }
        }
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
                let l = self.lang;
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.label(RichText::new(l.t("極限壓縮引擎", "Compression Engine")).size(11.5).color(p.text_secondary));
                });
                ui.add_space(16.0);

                let enabled = !self.is_busy();
                if nav_item(ui, p, self.tab == Tab::Pack, enabled, Tab::Pack, l.t("壓縮", "Pack")) {
                    self.tab = Tab::Pack;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Unpack, enabled, Tab::Unpack, l.t("解壓縮", "Unpack")) {
                    self.tab = Tab::Unpack;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Inspect, enabled, Tab::Inspect, l.t("檢視 / 驗證", "Inspect")) {
                    self.tab = Tab::Inspect;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Repair, enabled, Tab::Repair, l.t("修復", "Repair")) {
                    self.tab = Tab::Repair;
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Apps, enabled, Tab::Apps, l.t("應用庫", "Apps")) {
                    self.tab = Tab::Apps;
                    self.refresh_apps();
                    self.banner = None;
                }
                ui.add_space(2.0);
                if nav_item(ui, p, self.tab == Tab::Settings, enabled, Tab::Settings, l.t("設定", "Settings")) {
                    self.tab = Tab::Settings;
                    self.assoc_status = assoc::status();
                    self.cache_cfg = load_cache_config(&self.app_paths);
                    self.cache_info = cache_status(&self.app_paths);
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
                        let lang_btn = if l == Lang::ZhTw { "English" } else { "繁體中文" };
                        if secondary_button(ui, p, true, lang_btn) {
                            self.lang.toggle();
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(if self.dark_mode { l.t("深色", "Dark") } else { l.t("淺色", "Light") }).size(12.5).color(p.text_secondary));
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
                        Tab::Apps => self.draw_apps_page(ui, p),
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

/// 桌面捷徑 `--run <app.xce>` 專用的輕量無黑窗啟動視窗。
struct LauncherApp {
    lang: Lang,
    app_name: String,
    error: Option<String>,
    rx: Receiver<Result<(i32, bool), String>>,
}

impl eframe::App for LauncherApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = FluentPalette::dark();
        apply_fluent_theme(&ctx, p);

        if let Ok(res) = self.rx.try_recv() {
            match res {
                Ok(_) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(e) => {
                    self.error = Some(e);
                }
            }
        } else if self.error.is_none() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.mica_base).inner_margin(Margin::symmetric(20, 18)))
            .show(ui, |ui| {
                if let Some(err) = &self.error {
                    ui.label(
                        RichText::new(self.lang.t("啟動失敗", "Launch failed"))
                            .size(16.0)
                            .color(p.err_fg),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new(err).size(12.5).color(p.text_primary));
                    ui.add_space(12.0);
                    if accent_button(ui, p, true, self.lang.t("關閉", "Close"), 90.0) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(if self.lang == Lang::ZhTw {
                                format!("正在準備並執行「{}」...", self.app_name)
                            } else {
                                format!("Launching \"{}\"...", self.app_name)
                            })
                            .size(14.0)
                            .color(p.text_primary),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(self.lang.t(
                            "關閉目標 App 後會自動同步 Overlay 存檔並執行 LRU 快取管理。",
                            "Overlay saves sync and LRU cache prunes automatically after exit.",
                        ))
                        .size(11.5)
                        .color(p.text_secondary),
                    );
                }
            });
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() >= 2 && args[0] == "--run" {
        let archive = PathBuf::from(&args[1]);
        let extra = args[2..].to_vec();
        let app_name = archive
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "App".to_string());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let paths = AppPaths::default_system();
            let res = run_app(&paths, &archive, &extra, false, false).map_err(|e| format!("{e:#}"));
            let _ = tx.send(res);
        });
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("XCE Launcher")
                .with_inner_size([400.0, 128.0])
                .with_resizable(false),
            ..Default::default()
        };
        return eframe::run_native(
            "XCE Launcher",
            options,
            Box::new(move |cc| {
                setup_fonts(&cc.egui_ctx);
                apply_fluent_theme(&cc.egui_ctx, FluentPalette::dark());
                Ok(Box::new(LauncherApp {
                    lang: Lang::load(),
                    app_name,
                    error: None,
                    rx,
                }))
            }),
        );
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("XCE")
            .with_inner_size([880.0, 600.0])
            .with_min_inner_size([720.0, 480.0]),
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
