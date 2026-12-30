use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::codec_zstd::{default_threads, Mode};
use crate::format::{safe_join, AppMeta, ArchiveIndex};
use crate::{list_archive, pack_paths_with_meta, unpack_archive};

const STAMP_FILE: &str = ".xce_stamp.json";
const LOCK_FILE: &str = ".xce_running.lock";
const DELETED_FILE: &str = "deleted.json";

/// App Freezer 的本機狀態目錄結構（免管理員權限）。
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
}

impl AppPaths {
    pub fn from_root(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn default_system() -> Self {
        #[cfg(target_os = "windows")]
        let root = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .map(|d| PathBuf::from(d).join("xce"))
            .unwrap_or_else(|| std::env::temp_dir().join("xce"));
        #[cfg(not(target_os = "windows"))]
        let root = std::env::var_os("XDG_DATA_HOME")
            .map(|d| PathBuf::from(d).join("xce"))
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/xce"))
            })
            .unwrap_or_else(|| std::env::temp_dir().join("xce"));
        Self { root }
    }

    pub fn registry_file(&self) -> PathBuf {
        self.root.join("apps.json")
    }

    pub fn cache_config_file(&self) -> PathBuf {
        self.root.join("cache_config.json")
    }

    pub fn run_cache_dir(&self) -> PathBuf {
        self.root.join("run_cache")
    }

    pub fn app_data_dir(&self) -> PathBuf {
        self.root.join("app_data")
    }

    pub fn cache_dir_for(&self, app_id: &str) -> PathBuf {
        self.run_cache_dir().join(app_id)
    }

    pub fn overlay_dir_for(&self, app_id: &str) -> PathBuf {
        self.app_data_dir().join(app_id)
    }
}

/// LRU 快取容量與過期設定。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    pub max_cache_bytes: u64,
    pub max_age_days: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            max_cache_bytes: 2_000_000_000, // 2.00 GB
            max_age_days: 7,
        }
    }
}

/// 登記在 `apps.json` 中的已冷凍 App 項目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppRecord {
    pub id: String,
    pub name: String,
    pub archive_path: PathBuf,
    pub entry_exe: String,
    pub raw_bytes: u64,
    pub archive_bytes: u64,
    pub overlay_save: bool,
    pub last_launched_secs: Option<u64>,
    pub shortcut_path: Option<PathBuf>,
}

/// 寫在 `run_cache/<app_id>/.xce_stamp.json` 的基準資訊。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BaselineEntry {
    size: u64,
    mtime_secs: Option<i64>,
    blake3: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheStamp {
    archive_size: u64,
    archive_mtime_secs: Option<i64>,
    last_access_secs: u64,
    baseline: BTreeMap<String, BaselineEntry>,
}

/// 快取總覽統計。
#[derive(Debug, Clone)]
pub struct CacheStatus {
    pub total_bytes: u64,
    pub cached_apps: usize,
    pub active_apps: usize,
    pub max_cache_bytes: u64,
    pub max_age_days: u64,
}

/// 單一 App 的即時快取與存檔狀態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppRuntimeState {
    Frozen,
    Cached,
    Running,
}

pub struct FreezeOptions {
    pub name: Option<String>,
    pub entry_exe_rel: String,
    pub default_args: Vec<String>,
    pub mode: Mode,
    pub solid: bool,
    pub overlay_save: bool,
    pub create_shortcut_in: Option<PathBuf>,
    pub show_progress: bool,
}

struct LockGuard(PathBuf);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file_mtime_secs(path: &Path) -> Option<i64> {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

fn normalize_rel(s: &str) -> String {
    s.replace('\\', "/").trim_start_matches("./").to_string()
}

fn make_app_id(name: &str, out_archive: &Path) -> String {
    let mut h = blake3::Hasher::new();
    h.update(name.as_bytes());
    h.update(b"|");
    h.update(out_archive.to_string_lossy().as_bytes());
    h.update(b"|");
    h.update(&now_secs().to_le_bytes());
    let hex = h.finalize().to_hex().to_string();
    let slug: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(18)
        .collect();
    if slug.is_empty() {
        format!("app-{}", &hex[..12])
    } else {
        format!("{}-{}", slug.to_ascii_lowercase(), &hex[..8])
    }
}

pub fn load_cache_config(paths: &AppPaths) -> CacheConfig {
    fs::read_to_string(paths.cache_config_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_cache_config(paths: &AppPaths, cfg: &CacheConfig) -> Result<()> {
    fs::create_dir_all(&paths.root)?;
    let txt = serde_json::to_string_pretty(cfg)?;
    fs::write(paths.cache_config_file(), txt)?;
    Ok(())
}

pub fn load_registry(paths: &AppPaths) -> Vec<AppRecord> {
    fs::read_to_string(paths.registry_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_registry(paths: &AppPaths, apps: &[AppRecord]) -> Result<()> {
    fs::create_dir_all(&paths.root)?;
    let txt = serde_json::to_string_pretty(apps)?;
    fs::write(paths.registry_file(), txt)?;
    Ok(())
}

pub fn remove_registry_entry(paths: &AppPaths, app_id: &str) -> Result<()> {
    let mut apps = load_registry(paths);
    apps.retain(|a| a.id != app_id);
    save_registry(paths, &apps)
}

pub fn has_overlay_data(paths: &AppPaths, app_id: &str) -> bool {
    let od = paths.overlay_dir_for(app_id);
    let files_dir = od.join("files");
    let has_files = files_dir.exists()
        && WalkDir::new(&files_dir)
            .into_iter()
            .filter_map(|e| e.ok())
            .any(|e| e.file_type().is_file());
    let has_del = od.join(DELETED_FILE).exists();
    has_files || has_del
}

pub fn app_runtime_state(paths: &AppPaths, app_id: &str) -> AppRuntimeState {
    let cd = paths.cache_dir_for(app_id);
    if !cd.exists() {
        AppRuntimeState::Frozen
    } else if cd.join(LOCK_FILE).exists() {
        AppRuntimeState::Running
    } else {
        AppRuntimeState::Cached
    }
}

pub fn dir_size_bytes(dir: &Path) -> u64 {
    if !dir.exists() {
        return 0;
    }
    WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// 掃描資料夾內可作為入口程式的相對路徑清單（Windows: `.exe/.bat/.cmd`；Unix: 可執行檔）。
pub fn scan_candidate_exes(app_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in WalkDir::new(app_dir)
        .max_depth(4)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(app_dir) else {
            continue;
        };
        let rel_str = normalize_rel(&rel.to_string_lossy());
        #[cfg(target_os = "windows")]
        {
            let lower = rel_str.to_ascii_lowercase();
            if lower.ends_with(".exe")
                && !lower.contains("unins")
                && !lower.contains("crash")
                && !lower.contains("update")
            {
                out.push(rel_str);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = entry.metadata() {
                if meta.permissions().mode() & 0o111 != 0 {
                    out.push(rel_str);
                }
            }
        }
    }
    out.sort();
    out
}

/// 將資料夾型可攜式 App 冷凍成含 `AppMeta` 的 `.xce` 封存檔並登記至應用庫。
pub fn freeze_app(
    paths: &AppPaths,
    app_dir: &Path,
    out_archive: &Path,
    opts: FreezeOptions,
) -> Result<AppRecord> {
    if !app_dir.is_dir() {
        bail!("輸入路徑不是資料夾：{}", app_dir.display());
    }
    let root_name = app_dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app".to_string());
    let name = opts
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| root_name.clone());

    let entry_rel_clean = normalize_rel(&opts.entry_exe_rel);
    let candidate = safe_join(app_dir, &entry_rel_clean)?;
    if !candidate.is_file() {
        bail!("找不到指定的入口執行檔：{}", candidate.display());
    }

    let archive_entry_exe = format!("{root_name}/{entry_rel_clean}");
    let working_dir = Path::new(&archive_entry_exe)
        .parent()
        .map(|p| normalize_rel(&p.to_string_lossy()))
        .unwrap_or_default();

    let abs_out = if out_archive.is_absolute() {
        out_archive.to_path_buf()
    } else {
        std::env::current_dir()?.join(out_archive)
    };
    let app_id = make_app_id(&name, &abs_out);
    let meta = AppMeta {
        id: app_id.clone(),
        name: name.clone(),
        entry_exe: archive_entry_exe.clone(),
        default_args: opts.default_args,
        working_dir,
        overlay_save: opts.overlay_save,
    };

    let threads = default_threads();
    let stats = pack_paths_with_meta(
        &[app_dir.to_path_buf()],
        &abs_out,
        opts.mode,
        threads,
        true,
        opts.solid,
        0,
        0,
        opts.show_progress,
        Some(meta),
    )?;

    let shortcut_path = if let Some(dir) = opts.create_shortcut_in {
        Some(create_shortcut(&abs_out, &name, &dir)?)
    } else {
        None
    };

    let rec = AppRecord {
        id: app_id,
        name,
        archive_path: abs_out,
        entry_exe: archive_entry_exe,
        raw_bytes: stats.raw_bytes,
        archive_bytes: stats.archive_bytes,
        overlay_save: opts.overlay_save,
        last_launched_secs: None,
        shortcut_path,
    };

    let mut apps = load_registry(paths);
    apps.retain(|a| a.archive_path != rec.archive_path && a.id != rec.id);
    apps.push(rec.clone());
    save_registry(paths, &apps)?;
    Ok(rec)
}

fn build_baseline(index: &ArchiveIndex) -> BTreeMap<String, BaselineEntry> {
    let mut map = BTreeMap::new();
    for e in &index.entries {
        map.insert(
            normalize_rel(&e.rel_path),
            BaselineEntry {
                size: e.orig_size,
                mtime_secs: e.mtime_secs,
                blake3: e.full_blake3.clone(),
            },
        );
    }
    map
}

fn apply_overlay(cache_dir: &Path, overlay_dir: &Path) -> Result<()> {
    let del_path = overlay_dir.join(DELETED_FILE);
    if del_path.exists() {
        if let Ok(txt) = fs::read_to_string(&del_path) {
            if let Ok(list) = serde_json::from_str::<Vec<String>>(&txt) {
                for rel in list {
                    if let Ok(target) = safe_join(cache_dir, &rel) {
                        if target.is_file() {
                            let _ = fs::remove_file(&target);
                        }
                    }
                }
            }
        }
    }

    let files_dir = overlay_dir.join("files");
    if !files_dir.exists() {
        return Ok(());
    }
    for entry in WalkDir::new(&files_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&files_dir) else {
            continue;
        };
        let rel_str = normalize_rel(&rel.to_string_lossy());
        let dst = safe_join(cache_dir, &rel_str)?;
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(entry.path(), &dst)?;
    }
    Ok(())
}

fn hash_file_blake3(path: &Path) -> Result<String> {
    let data = fs::read(path)?;
    Ok(blake3::hash(&data).to_hex().to_string())
}

fn capture_overlay(
    cache_dir: &Path,
    overlay_dir: &Path,
    baseline: &BTreeMap<String, BaselineEntry>,
) -> Result<()> {
    let files_dir = overlay_dir.join("files");
    let mut seen = BTreeSet::new();
    let mut saved_any = false;

    for entry in WalkDir::new(cache_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(cache_dir) else {
            continue;
        };
        let rel_str = normalize_rel(&rel.to_string_lossy());
        if rel_str == STAMP_FILE || rel_str == LOCK_FILE {
            continue;
        }
        seen.insert(rel_str.clone());

        let meta = entry.metadata()?;
        let cur_size = meta.len();
        let cur_mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);

        let is_changed = match baseline.get(&rel_str) {
            None => true,
            Some(b) => {
                if cur_size != b.size {
                    true
                } else if cur_mtime == b.mtime_secs {
                    false
                } else {
                    hash_file_blake3(entry.path())? != b.blake3
                }
            }
        };

        let dst = safe_join(&files_dir, &rel_str)?;
        if is_changed {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &dst)?;
            saved_any = true;
        } else if dst.exists() {
            let _ = fs::remove_file(&dst);
        }
    }

    let mut deleted: Vec<String> = baseline
        .keys()
        .filter(|k| !seen.contains(*k))
        .cloned()
        .collect();
    deleted.sort();

    if !deleted.is_empty() {
        fs::create_dir_all(overlay_dir)?;
        fs::write(overlay_dir.join(DELETED_FILE), serde_json::to_string_pretty(&deleted)?)?;
    } else {
        let _ = fs::remove_file(overlay_dir.join(DELETED_FILE));
    }

    if !saved_any && files_dir.exists() {
        let still_has_file = WalkDir::new(&files_dir)
            .into_iter()
            .filter_map(|e| e.ok())
            .any(|e| e.file_type().is_file());
        if !still_has_file {
            let _ = fs::remove_dir_all(&files_dir);
        }
    }
    Ok(())
}

/// 準備快取目錄（熱快取直接重用，否則驗證解壓並套用 Overlay），回傳 `(cache_dir, meta, was_warm)`。
pub fn prepare_app_cache(
    paths: &AppPaths,
    archive_path: &Path,
    show_progress: bool,
) -> Result<(PathBuf, AppMeta, bool)> {
    let index = list_archive(archive_path)?;
    let meta = index
        .app
        .clone()
        .context("此 .xce 封存檔不含 App 啟動資訊，請先使用 `xce freeze` 建立")?;

    let arch_meta = fs::metadata(archive_path)?;
    let arch_size = arch_meta.len();
    let arch_mtime = file_mtime_secs(archive_path);
    let cache_dir = paths.cache_dir_for(&meta.id);
    let stamp_path = cache_dir.join(STAMP_FILE);
    let exe_path = safe_join(&cache_dir, &meta.entry_exe)?;

    let mut warm = false;
    let mut stamp: Option<CacheStamp> = None;
    if stamp_path.exists() && exe_path.is_file() {
        if let Ok(txt) = fs::read_to_string(&stamp_path) {
            if let Ok(s) = serde_json::from_str::<CacheStamp>(&txt) {
                if s.archive_size == arch_size && s.archive_mtime_secs == arch_mtime {
                    warm = true;
                    stamp = Some(s);
                }
            }
        }
    }

    let mut final_stamp = if let Some(mut s) = stamp {
        s.last_access_secs = now_secs();
        s
    } else {
        if cache_dir.exists() && !cache_dir.join(LOCK_FILE).exists() {
            let _ = fs::remove_dir_all(&cache_dir);
        }
        fs::create_dir_all(&cache_dir)?;
        unpack_archive(archive_path, &cache_dir, show_progress)?;
        if meta.overlay_save {
            apply_overlay(&cache_dir, &paths.overlay_dir_for(&meta.id))?;
        }
        CacheStamp {
            archive_size: arch_size,
            archive_mtime_secs: arch_mtime,
            last_access_secs: now_secs(),
            baseline: build_baseline(&index),
        }
    };

    final_stamp.last_access_secs = now_secs();
    fs::write(&stamp_path, serde_json::to_string(&final_stamp)?)?;
    Ok((cache_dir, meta, warm))
}

fn normalize_path_cmp(s: &str) -> String {
    let norm = s.replace('\\', "/");
    #[cfg(target_os = "windows")]
    {
        norm.to_ascii_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        norm
    }
}

fn dir_prefix_cmp(dir: &Path) -> String {
    let mut p = normalize_path_cmp(&dir.to_string_lossy());
    if !p.ends_with('/') {
        p.push('/');
    }
    p
}

fn is_generic_exe_name(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "conhost.exe"
            | "explorer.exe"
            | "uninstall.exe"
            | "update.exe"
            | "updater.exe"
            | "crashpad_handler.exe"
            | "python.exe"
            | "pythonw.exe"
            | "node.exe"
            | "java.exe"
            | "javaw.exe"
            | "sh"
            | "bash"
            | "python"
            | "python3"
            | "node"
    )
}

/// 檢查系統上是否有同名執行檔正從「本次快取目錄以外」的路徑執行（避免單實例鎖打架造成游標狂閃）。
pub fn find_external_conflicts(
    running_paths: &[String],
    cache_dir: &Path,
    candidate_exe_names: &[String],
) -> Vec<String> {
    let prefix = dir_prefix_cmp(cache_dir);
    let wanted: BTreeSet<String> = candidate_exe_names
        .iter()
        .map(|s| {
            #[cfg(target_os = "windows")]
            {
                s.to_ascii_lowercase()
            }
            #[cfg(not(target_os = "windows"))]
            {
                s.clone()
            }
        })
        .filter(|s| !s.is_empty() && !is_generic_exe_name(s))
        .collect();

    if wanted.is_empty() {
        return Vec::new();
    }

    let mut hits = BTreeSet::new();
    for raw in running_paths {
        let norm = normalize_path_cmp(raw);
        if norm.starts_with(&prefix) {
            continue;
        }
        let base = norm.rsplit('/').next().unwrap_or("");
        if wanted.contains(base) {
            hits.insert(raw.clone());
        }
    }
    hits.into_iter().collect()
}

/// 檢查是否仍有任何存活程序位於指定的快取目錄內（處理 Squirrel / Electron 跳板殼提早退出）。
pub fn has_active_process_in_dir(running_paths: &[String], cache_dir: &Path) -> bool {
    let prefix = dir_prefix_cmp(cache_dir);
    running_paths
        .iter()
        .any(|raw| normalize_path_cmp(raw).starts_with(&prefix))
}

#[cfg(target_os = "windows")]
fn list_running_executable_paths() -> Vec<String> {
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object { $_.ExecutablePath } | ForEach-Object { $_.ExecutablePath }",
        ])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(target_os = "linux")]
fn list_running_executable_paths() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir("/proc") {
        for entry in rd.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
                if let Ok(p) = fs::read_link(entry.path().join("exe")) {
                    out.push(p.to_string_lossy().to_string());
                }
            }
        }
    }
    out
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn list_running_executable_paths() -> Vec<String> {
    Vec::new()
}

fn collect_archive_exe_names(index: &ArchiveIndex, entry_exe: &str) -> Vec<String> {
    let mut names = BTreeSet::new();
    if let Some(b) = Path::new(entry_exe).file_name().and_then(|s| s.to_str()) {
        names.insert(b.to_string());
    }
    for e in &index.entries {
        if let Some(b) = Path::new(&e.rel_path).file_name().and_then(|s| s.to_str()) {
            #[cfg(target_os = "windows")]
            if b.to_ascii_lowercase().ends_with(".exe") && !b.to_ascii_lowercase().contains("unins") {
                names.insert(b.to_string());
            }
        }
    }
    names.into_iter().collect()
}

/// 啟動已冷凍的 `.xce` App，結束後保存 Overlay 差異並執行 LRU 快取回收。
pub fn run_app(
    paths: &AppPaths,
    archive_path: &Path,
    extra_args: &[String],
    clean_on_exit: bool,
    show_progress: bool,
) -> Result<(i32, bool)> {
    run_app_with_options(paths, archive_path, extra_args, clean_on_exit, false, show_progress)
}

/// 支援 `--force` 略過外部同名程序衝突防呆的完整啟動介面。
pub fn run_app_with_options(
    paths: &AppPaths,
    archive_path: &Path,
    extra_args: &[String],
    clean_on_exit: bool,
    force: bool,
    show_progress: bool,
) -> Result<(i32, bool)> {
    // 啟動前衝突檢查：在花時間冷解壓前先攔截，避免單實例鎖打架造成游標沙漏狂閃
    if !force {
        let index = list_archive(archive_path)?;
        if let Some(meta) = &index.app {
            let cache_dir = paths.cache_dir_for(&meta.id);
            let exe_names = collect_archive_exe_names(&index, &meta.entry_exe);
            let running = list_running_executable_paths();
            let conflicts = find_external_conflicts(&running, &cache_dir, &exe_names);
            if !conflicts.is_empty() {
                bail!(
                    "偵測到系統上已有同名程式正在從其他路徑執行（{}），請先關閉該程式以免單實例鎖衝突（或加 --force 強制啟動）",
                    conflicts[0]
                );
            }
        }
    }

    let (cache_dir, meta, warm) = prepare_app_cache(paths, archive_path, show_progress)?;
    let stamp: CacheStamp = serde_json::from_str(&fs::read_to_string(cache_dir.join(STAMP_FILE))?)?;
    let exe_path = safe_join(&cache_dir, &meta.entry_exe)?;
    if !exe_path.is_file() {
        bail!("找不到入口執行檔：{}", exe_path.display());
    }
    let work_dir = if meta.working_dir.trim().is_empty() {
        exe_path.parent().unwrap_or(&cache_dir).to_path_buf()
    } else {
        safe_join(&cache_dir, &meta.working_dir)?
    };

    let lock_path = cache_dir.join(LOCK_FILE);
    fs::write(&lock_path, std::process::id().to_string())?;
    let _guard = LockGuard(lock_path);

    // 更新最後啟動時間
    let mut apps = load_registry(paths);
    if let Some(rec) = apps.iter_mut().find(|a| a.id == meta.id) {
        rec.last_launched_secs = Some(now_secs());
        let _ = save_registry(paths, &apps);
    }

    let mut cmd = Command::new(&exe_path);
    cmd.current_dir(&work_dir);
    cmd.args(&meta.default_args);
    cmd.args(extra_args);
    let status = cmd
        .status()
        .with_context(|| format!("無法啟動 App：{}", exe_path.display()))?;

    // 追蹤快取目錄內所有衍生子程序（解決 Squirrel / Electron 跳板殼提早退出的 Bug）
    loop {
        let running = list_running_executable_paths();
        if !has_active_process_in_dir(&running, &cache_dir) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }

    drop(_guard);

    if meta.overlay_save {
        capture_overlay(&cache_dir, &paths.overlay_dir_for(&meta.id), &stamp.baseline)?;
    }

    if clean_on_exit {
        let _ = fs::remove_dir_all(&cache_dir);
    } else {
        let cfg = load_cache_config(paths);
        let _ = evict_lru_cache(paths, &cfg, None);
    }

    Ok((status.code().unwrap_or(-1), warm))
}

/// 僅為測試／外部控制使用：手動同步目前快取狀態並執行 LRU 清理。
pub fn sync_overlay_and_prune(
    paths: &AppPaths,
    app_id: &str,
    clean_on_exit: bool,
) -> Result<()> {
    let cache_dir = paths.cache_dir_for(app_id);
    let stamp_path = cache_dir.join(STAMP_FILE);
    if stamp_path.exists() {
        let stamp: CacheStamp = serde_json::from_str(&fs::read_to_string(&stamp_path)?)?;
        capture_overlay(&cache_dir, &paths.overlay_dir_for(app_id), &stamp.baseline)?;
    }
    if clean_on_exit && cache_dir.exists() && !cache_dir.join(LOCK_FILE).exists() {
        let _ = fs::remove_dir_all(&cache_dir);
    } else {
        let cfg = load_cache_config(paths);
        let _ = evict_lru_cache(paths, &cfg, None);
    }
    Ok(())
}

pub fn clear_app_cache(paths: &AppPaths, app_id: &str) -> Result<bool> {
    let cd = paths.cache_dir_for(app_id);
    if !cd.exists() {
        return Ok(false);
    }
    if cd.join(LOCK_FILE).exists() {
        bail!("該 App 正在執行中，無法清除快取");
    }
    fs::remove_dir_all(&cd)?;
    Ok(true)
}

pub fn clear_all_caches(paths: &AppPaths) -> Result<(usize, u64)> {
    let root = paths.run_cache_dir();
    if !root.exists() {
        return Ok((0, 0));
    }
    let mut removed = 0usize;
    let mut freed = 0u64;
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let p = entry.path();
        if !p.is_dir() || p.join(LOCK_FILE).exists() {
            continue;
        }
        freed += dir_size_bytes(&p);
        if fs::remove_dir_all(&p).is_ok() {
            removed += 1;
        }
    }
    Ok((removed, freed))
}

pub fn cache_status(paths: &AppPaths) -> CacheStatus {
    let cfg = load_cache_config(paths);
    let root = paths.run_cache_dir();
    let mut total_bytes = 0u64;
    let mut cached_apps = 0usize;
    let mut active_apps = 0usize;
    if let Ok(rd) = fs::read_dir(&root) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                cached_apps += 1;
                if p.join(LOCK_FILE).exists() {
                    active_apps += 1;
                }
                total_bytes += dir_size_bytes(&p);
            }
        }
    }
    CacheStatus {
        total_bytes,
        cached_apps,
        active_apps,
        max_cache_bytes: cfg.max_cache_bytes,
        max_age_days: cfg.max_age_days,
    }
}

/// 依 `max_age_days` 與 `max_cache_bytes` 清除最久未使用的非鎖定快取（絕不動 `app_data`）。
pub fn evict_lru_cache(
    paths: &AppPaths,
    cfg: &CacheConfig,
    active_id: Option<&str>,
) -> Result<(usize, u64)> {
    let root = paths.run_cache_dir();
    if !root.exists() {
        return Ok((0, 0));
    }
    let now = now_secs();
    let max_age_secs = cfg.max_age_days.saturating_mul(86_400);

    struct Item {
        path: PathBuf,
        size: u64,
        last_access: u64,
        locked: bool,
    }

    let mut items = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        let locked = active_id == Some(id.as_str()) || p.join(LOCK_FILE).exists();
        let last_access = fs::read_to_string(p.join(STAMP_FILE))
            .ok()
            .and_then(|s| serde_json::from_str::<CacheStamp>(&s).ok())
            .map(|s| s.last_access_secs)
            .or_else(|| file_mtime_secs(&p).map(|v| v.max(0) as u64))
            .unwrap_or(0);
        items.push(Item {
            size: dir_size_bytes(&p),
            path: p,
            last_access,
            locked,
        });
    }

    let mut removed = 0usize;
    let mut freed = 0u64;
    let mut remaining = Vec::new();

    for it in items {
        let expired = !it.locked && max_age_secs > 0 && now.saturating_sub(it.last_access) > max_age_secs;
        if expired {
            if fs::remove_dir_all(&it.path).is_ok() {
                removed += 1;
                freed += it.size;
            }
        } else {
            remaining.push(it);
        }
    }

    let mut total: u64 = remaining.iter().map(|i| i.size).sum();
    if cfg.max_cache_bytes > 0 && total > cfg.max_cache_bytes {
        remaining.sort_by_key(|i| i.last_access);
        for it in remaining {
            if total <= cfg.max_cache_bytes {
                break;
            }
            if it.locked {
                continue;
            }
            if fs::remove_dir_all(&it.path).is_ok() {
                removed += 1;
                freed += it.size;
                total = total.saturating_sub(it.size);
            }
        }
    }

    Ok((removed, freed))
}

#[cfg(target_os = "windows")]
fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

#[cfg(target_os = "windows")]
pub fn create_shortcut(archive_path: &Path, name: &str, target_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(target_dir)?;
    let safe_name: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let lnk_path = target_dir.join(format!("{safe_name}.lnk"));

    let cur_exe = std::env::current_exe().context("無法取得目前執行檔路徑")?;
    let exe_dir = cur_exe.parent().unwrap_or_else(|| Path::new("."));
    let gui_exe = exe_dir.join("xce-gui.exe");
    let (target_exe, args) = if gui_exe.is_file() {
        (gui_exe, format!("--run \"{}\"", archive_path.display()))
    } else {
        (cur_exe, format!("run \"{}\"", archive_path.display()))
    };

    let work_dir = archive_path
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $sc = $ws.CreateShortcut('{lnk}'); \
         $sc.TargetPath = '{tgt}'; \
         $sc.Arguments = '{args}'; \
         $sc.WorkingDirectory = '{wd}'; \
         $sc.Description = 'Launch {desc} via XCE App Freezer'; \
         $sc.Save()",
        lnk = ps_escape(&lnk_path.to_string_lossy()),
        tgt = ps_escape(&target_exe.to_string_lossy()),
        args = ps_escape(&args),
        wd = ps_escape(&work_dir.to_string_lossy()),
        desc = ps_escape(name),
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .context("無法呼叫 PowerShell 建立捷徑")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("建立桌面捷徑失敗：{err}");
    }
    Ok(lnk_path)
}

#[cfg(not(target_os = "windows"))]
pub fn create_shortcut(_archive_path: &Path, _name: &str, _target_dir: &Path) -> Result<PathBuf> {
    bail!("目前僅支援於 Windows 建立 .lnk 捷徑")
}

/// 取得 Windows 桌面路徑（供 GUI 預設建立捷徑使用）。
pub fn desktop_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("USERPROFILE").map(|u| PathBuf::from(u).join("Desktop"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Desktop"))
    }
}

/// 觸發寫入檔案前先確保父目錄存在的小工具（供測試使用）。
pub fn touch_registry_init(paths: &AppPaths) -> Result<()> {
    fs::create_dir_all(&paths.root)?;
    if !paths.registry_file().exists() {
        let _ = File::create(paths.registry_file())?;
        fs::write(paths.registry_file(), "[]")?;
    }
    Ok(())
}
