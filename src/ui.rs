use std::io::{self, Write};
use std::path::PathBuf;

use anyhow::Result;
use rfd::FileDialog;

use xce::codec_zstd::{auto_mode_for_bandwidth, default_threads, Mode};
use xce::constants::{APP_NAME, DEFAULT_EXT};
use xce::i18n::Lang;
use xce::{
    is_stream_archive, list_archive, pack_paths_budgeted, repair_and_verify, unpack_archive,
    unpack_stream, verify_archive,
};

use crate::fmt_bytes;

fn print_banner(lang: Lang) {
    println!();
    println!("============================================================");
    println!(
        "   XCE v{}  -  {}",
        env!("CARGO_PKG_VERSION"),
        lang.t("極限自適應壓縮引擎", "eXtreme Compression Engine")
    );
    println!(
        "   {}",
        lang.t(
            &format!("跨平台純 Rust 無損自適應壓縮工具 (.{DEFAULT_EXT})"),
            &format!("Portable Pure-Rust Adaptive Compressor (.{DEFAULT_EXT})"),
        )
    );
    println!("============================================================");
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let trimmed = line.trim();
    // Strip surrounding quotes added by drag-and-drop in terminals.
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(trimmed);
    Ok(unquoted.to_string())
}

fn prompt_default(label: &str, default: &str) -> Result<String> {
    let input = prompt(&format!("{label} [{default}]: "))?;
    if input.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(input)
    }
}

fn prompt_yes_no(label: &str, default_yes: bool) -> Result<bool> {
    let hint = if default_yes { "Y/n" } else { "y/N" };
    let ans = prompt(&format!("{label} ({hint}): "))?.to_ascii_lowercase();
    Ok(match ans.as_str() {
        "y" | "yes" => true,
        "n" | "no" => false,
        "" => default_yes,
        _ => default_yes,
    })
}

fn pause(lang: Lang) {
    let _ = prompt(lang.t("\n按 Enter 返回主選單...", "\nPress Enter to return to the menu..."));
}

fn pick_archive_dialog(lang: Lang, title: &str) -> Option<PathBuf> {
    println!(
        "{}",
        if lang == Lang::ZhTw {
            format!("正在開啟檔案總管：{title}...")
        } else {
            format!("Opening File Explorer: {title}...")
        }
    );
    FileDialog::new()
        .set_title(title)
        .add_filter("XCE Archive", &[DEFAULT_EXT])
        .add_filter("All Files", &["*"])
        .pick_file()
}

fn action_pack(lang: Lang) -> Result<()> {
    println!(
        "\n{}",
        lang.t("--- 壓縮檔案 / 資料夾 ---", "--- Pack Files / Folder ---")
    );
    println!(
        "{}",
        lang.t(
            "  [1] 透過檔案總管選擇檔案（可多選）",
            "  [1] Pick file(s) via File Explorer (multi-select)"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [2] 透過檔案總管選擇資料夾",
            "  [2] Pick folder via File Explorer"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [3] 手動輸入或拖拉路徑",
            "  [3] Enter / drag-and-drop path manually"
        )
    );
    let src_choice = prompt_default(lang.t("來源", "Source"), "1")?;

    let inputs: Vec<PathBuf> = match src_choice.as_str() {
        "1" => {
            println!(
                "{}",
                lang.t(
                    "正在開啟檔案總管以選擇檔案...",
                    "Opening File Explorer to select file(s)..."
                )
            );
            match FileDialog::new()
                .set_title(lang.t("XCE - 選擇要壓縮的檔案", "XCE - Select File(s) to Pack"))
                .pick_files()
            {
                Some(list) if !list.is_empty() => list,
                _ => {
                    println!("{}", lang.t("已取消。", "Cancelled."));
                    return Ok(());
                }
            }
        }
        "2" => {
            println!(
                "{}",
                lang.t(
                    "正在開啟檔案總管以選擇資料夾...",
                    "Opening File Explorer to select a folder..."
                )
            );
            match FileDialog::new()
                .set_title(lang.t("XCE - 選擇要壓縮的資料夾", "XCE - Select Folder to Pack"))
                .pick_folder()
            {
                Some(dir) => vec![dir],
                None => {
                    println!("{}", lang.t("已取消。", "Cancelled."));
                    return Ok(());
                }
            }
        }
        _ => {
            let raw = prompt(lang.t("輸入檔案或資料夾路徑：", "Input file or folder path: "))?;
            if raw.is_empty() {
                println!("{}", lang.t("已取消。", "Cancelled."));
                return Ok(());
            }
            let p = PathBuf::from(raw);
            if !p.exists() {
                println!(
                    "{}",
                    if lang == Lang::ZhTw {
                        format!("錯誤：找不到路徑：{}", p.display())
                    } else {
                        format!("Error: path does not exist: {}", p.display())
                    }
                );
                return Ok(());
            }
            vec![p]
        }
    };

    if lang == Lang::ZhTw {
        println!("已選擇 {} 個項目：", inputs.len());
    } else {
        println!("Selected {} item(s):", inputs.len());
    }
    for p in &inputs {
        println!("  - {}", p.display());
    }

    let first = &inputs[0];
    let default_stem = if inputs.len() == 1 {
        first
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "archive".to_string())
    } else {
        "bundle".to_string()
    };
    let default_dir = first
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let default_name = format!("{default_stem}.{DEFAULT_EXT}");

    println!(
        "\n{}",
        lang.t(
            "正在開啟儲存對話框選擇輸出封存檔...",
            "Opening Save dialog for output archive..."
        )
    );
    let out_path = match FileDialog::new()
        .set_title(lang.t("XCE - 選擇封存檔儲存位置", "XCE - Save Archive As"))
        .set_directory(&default_dir)
        .set_file_name(&default_name)
        .add_filter("XCE Archive", &[DEFAULT_EXT])
        .save_file()
    {
        Some(mut p) => {
            if p.extension().is_none() {
                p.set_extension(DEFAULT_EXT);
            }
            p
        }
        None => {
            println!("{}", lang.t("已取消。", "Cancelled."));
            return Ok(());
        }
    };

    println!(
        "\n{}",
        lang.t(
            "請選擇壓縮強度（數字越小越快、越大體積越小）：",
            "Select compression strength (weaker=faster, stronger=smaller):"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [1] Fast     （極速 Zstd-3，最適合快速傳輸）",
            "  [1] Fast     (Zstd-3, fastest, best for quick transfer)"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [2] Balanced （平衡 Zstd-9，速度與壓縮率兼顧）",
            "  [2] Balanced (Zstd-9, good ratio & speed)"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [3] Extreme  （極限 Zstd-19，體積更小、速度適中）",
            "  [3] Extreme  (Zstd-19, smaller, moderate speed)"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [4] Ultra    （超極限：多區塊並行 LZMA2-9e / BCJ2 / Zstd-22 / Precomp）",
            "  [4] Ultra    (Parallel LZMA2-9e / BCJ2 / Zstd-22 LDM / Precomp)"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [5] Max      （終極：迭代壓榨 + PAQ8 Context Mixing，最慢但壓到極限）",
            "  [5] Max      (Parallel Ultra + safe Context Mixing, slowest, max ratio)"
        )
    );
    println!(
        "{}",
        lang.t(
            "  [6] Auto     （依目標網路頻寬自動挑選最快模式）",
            "  [6] Auto     (pick fastest mode for target bandwidth)"
        )
    );
    let mode_choice = prompt_default(lang.t("壓縮強度", "Strength"), "1")?;
    let chosen_mode = match mode_choice.as_str() {
        "2" => Mode::Balanced,
        "3" => Mode::Extreme,
        "4" => Mode::Ultra,
        "5" => Mode::Max,
        "6" => {
            let bw_s = prompt_default(
                lang.t("目標網路頻寬（MB/s）", "Target bandwidth in MB/s"),
                "10",
            )?;
            let bw: f64 = bw_s.parse::<f64>().unwrap_or(10.0).max(0.01);
            let m = auto_mode_for_bandwidth(bw);
            if lang == Lang::ZhTw {
                println!("自動選擇模式：{}", m.label());
            } else {
                println!("Auto-selected mode: {}", m.label());
            }
            m
        }
        _ => Mode::Fast,
    };

    let time_budget: u64 = if chosen_mode == Mode::Max {
        let tb_s = prompt_default(
            lang.t(
                "最大執行時間預算（秒，0 = 自動壓到極限點停止）",
                "Max time budget in seconds (0 = auto-stop at limit)",
            ),
            "0",
        )?;
        tb_s.parse::<u64>().unwrap_or(0)
    } else {
        0
    };
    let enable_solid = prompt_yes_no(
        lang.t(
            "是否啟用 Solid 跨檔合併壓縮（資料夾更省空間）？",
            "Enable Solid cross-file compression (smaller for folders)?",
        ),
        false,
    )?;
    let enable_dedup = prompt_yes_no(
        lang.t(
            "是否啟用 FastCDC 跨檔內容去重？",
            "Enable FastCDC cross-file deduplication?",
        ),
        true,
    )?;
    let rec_s = prompt_default(
        lang.t(
            "Reed-Solomon 恢復記錄比例 %（0 = 關閉，1-50）",
            "Reed-Solomon recovery record % (0 to disable, 1-50)",
        ),
        "0",
    )?;
    let recovery: u8 = rec_s.parse::<u8>().unwrap_or(0).min(50);
    let threads = default_threads();

    println!("\n{}", lang.t("正在壓縮...", "Packing..."));
    let stats = pack_paths_budgeted(
        &inputs,
        &out_path,
        chosen_mode,
        threads,
        enable_dedup,
        enable_solid,
        recovery,
        time_budget,
        true,
    )?;
    let ratio = if stats.raw_bytes == 0 {
        100.0
    } else {
        stats.archive_bytes as f64 / stats.raw_bytes as f64 * 100.0
    };
    let spd = (stats.raw_bytes as f64 / 1e6) / stats.elapsed_secs.max(1e-6);

    let codecs_str = stats
        .codec_counts
        .iter()
        .map(|(k, v)| format!("{k} x{v}"))
        .collect::<Vec<_>>()
        .join(", ");

    if lang == Lang::ZhTw {
        println!("\n完成 [{} | {threads} 執行緒]：共 {} 個檔案", chosen_mode.label(), stats.files);
        println!(
            "  原始大小 : {}\n  封存大小 : {}（壓縮率 {ratio:.2}%，資料 {}）\n  儲存位置 : {}",
            fmt_bytes(stats.raw_bytes),
            fmt_bytes(stats.archive_bytes),
            fmt_bytes(stats.comp_bytes),
            out_path.display()
        );
        if stats.solid_blocks > 0 {
            println!(
                "  Solid    : 已將 {} 個檔案合併至 {} 個共用區塊",
                stats.solid_files, stats.solid_blocks
            );
        }
        if stats.dedup_chunks > 0 {
            println!(
                "  去重     : 命中 {} 個重複區塊，省下 {}",
                stats.dedup_chunks,
                fmt_bytes(stats.dedup_saved_bytes)
            );
        }
        if stats.recovery_percent > 0 {
            println!("  恢復記錄 : Reed-Solomon 約 {}%（REC!）", stats.recovery_percent);
        }
        println!("  耗時     : {:.2} 秒（{spd:.1} MB/s）", stats.elapsed_secs);
        println!("  採用策略 : {codecs_str}");
    } else {
        println!("\nDone [{} | {threads}T]: {} file(s)", chosen_mode.label(), stats.files);
        println!(
            "  Original : {}\n  Archive  : {} ({ratio:.2}%, payload {})\n  Saved to : {}",
            fmt_bytes(stats.raw_bytes),
            fmt_bytes(stats.archive_bytes),
            fmt_bytes(stats.comp_bytes),
            out_path.display()
        );
        if stats.solid_blocks > 0 {
            println!(
                "  Solid    : {} file(s) merged into {} shared block(s)",
                stats.solid_files, stats.solid_blocks
            );
        }
        if stats.dedup_chunks > 0 {
            println!(
                "  Dedup    : {} duplicate chunk(s), saved {}",
                stats.dedup_chunks,
                fmt_bytes(stats.dedup_saved_bytes)
            );
        }
        if stats.recovery_percent > 0 {
            println!("  Recovery : Reed-Solomon ~{}% (REC!)", stats.recovery_percent);
        }
        println!("  Time     : {:.2} s ({spd:.1} MB/s)", stats.elapsed_secs);
        println!("  Codecs   : {codecs_str}");
    }
    Ok(())
}

fn action_unpack(lang: Lang) -> Result<()> {
    println!("\n{}", lang.t("--- 解壓縮封存檔 ---", "--- Unpack Archive ---"));
    let Some(archive) = pick_archive_dialog(
        lang,
        lang.t("XCE - 選擇要解壓縮的封存檔", "XCE - Select Archive to Unpack"),
    ) else {
        println!("{}", lang.t("已取消。", "Cancelled."));
        return Ok(());
    };
    if lang == Lang::ZhTw {
        println!("已選擇封存檔：{}", archive.display());
    } else {
        println!("Selected archive: {}", archive.display());
    }

    println!(
        "{}",
        lang.t(
            "正在開啟檔案總管選擇解壓目標資料夾...",
            "Opening File Explorer to choose destination folder..."
        )
    );
    let start_dir = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let Some(out_dir) = FileDialog::new()
        .set_title(lang.t("XCE - 選擇解壓目標資料夾", "XCE - Select Destination Folder"))
        .set_directory(&start_dir)
        .pick_folder()
    else {
        println!("{}", lang.t("已取消。", "Cancelled."));
        return Ok(());
    };

    if lang == Lang::ZhTw {
        println!("\n正在解壓縮至 {} ...", out_dir.display());
    } else {
        println!("\nUnpacking to {} ...", out_dir.display());
    }
    let (files, bytes, secs) = if is_stream_archive(&archive).unwrap_or(false) {
        let mut r = io::BufReader::new(std::fs::File::open(&archive)?);
        unpack_stream(&mut r, &out_dir)?
    } else {
        unpack_archive(&archive, &out_dir, true)?
    };
    let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
    if lang == Lang::ZhTw {
        println!(
            "\n已解壓並通過 BLAKE3 驗證：{files} 個檔案（{}），耗時 {secs:.2} 秒（{spd:.1} MB/s）\n  -> {}",
            fmt_bytes(bytes),
            out_dir.display()
        );
    } else {
        println!(
            "\nExtracted & BLAKE3-verified {files} file(s) ({}) in {secs:.2} s ({spd:.1} MB/s)\n  -> {}",
            fmt_bytes(bytes),
            out_dir.display()
        );
    }
    Ok(())
}

fn action_list(lang: Lang) -> Result<()> {
    println!("\n{}", lang.t("--- 檢視封存檔內容 ---", "--- List Archive Contents ---"));
    let Some(archive) = pick_archive_dialog(
        lang,
        lang.t("XCE - 選擇要檢視的封存檔", "XCE - Select Archive to Inspect"),
    ) else {
        println!("{}", lang.t("已取消。", "Cancelled."));
        return Ok(());
    };
    let index = list_archive(&archive)?;
    if lang == Lang::ZhTw {
        println!("建立工具：{}", index.created_with);
        println!(
            "{:<12} {:>12} {:>12} {:>8}  {}",
            "策略", "原始大小", "壓後大小", "壓縮率", "路徑"
        );
    } else {
        println!("Created by: {}", index.created_with);
        println!(
            "{:<12} {:>12} {:>12} {:>8}  {}",
            "CODEC", "ORIGINAL", "STORED", "RATIO", "PATH"
        );
    }
    let mut sum_raw = 0u64;
    let mut sum_comp = 0u64;
    for e in &index.entries {
        let comp: u64 = e.chunks.iter().map(|c| c.comp_len).sum();
        sum_raw += e.orig_size;
        sum_comp += comp;
        let r = if e.orig_size == 0 {
            100.0
        } else {
            comp as f64 / e.orig_size as f64 * 100.0
        };
        let tag = if e.lossy { "LOSSY" } else { &e.codec_summary };
        println!(
            "{:<12} {:>12} {:>12} {:>7.2}%  {}",
            tag,
            fmt_bytes(e.orig_size),
            fmt_bytes(comp),
            r,
            e.rel_path
        );
    }
    let total_r = if sum_raw == 0 {
        100.0
    } else {
        sum_comp as f64 / sum_raw as f64 * 100.0
    };
    if lang == Lang::ZhTw {
        println!(
            "總計：{} 個檔案 | {} -> {}（{total_r:.2}%）",
            index.entries.len(),
            fmt_bytes(sum_raw),
            fmt_bytes(sum_comp)
        );
    } else {
        println!(
            "Total: {} file(s) | {} -> {} ({total_r:.2}%)",
            index.entries.len(),
            fmt_bytes(sum_raw),
            fmt_bytes(sum_comp)
        );
    }
    Ok(())
}

fn action_verify(lang: Lang) -> Result<()> {
    println!("\n{}", lang.t("--- 驗證封存檔完整性 ---", "--- Verify Archive Integrity ---"));
    let Some(archive) = pick_archive_dialog(
        lang,
        lang.t("XCE - 選擇要驗證的封存檔", "XCE - Select Archive to Verify"),
    ) else {
        println!("{}", lang.t("已取消。", "Cancelled."));
        return Ok(());
    };
    let (files, bytes, secs) = verify_archive(&archive)?;
    let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
    if lang == Lang::ZhTw {
        println!(
            "\n驗證通過：{files} 個檔案（{}）皆通過 BLAKE3 完整性檢查，耗時 {secs:.2} 秒（{spd:.1} MB/s）",
            fmt_bytes(bytes)
        );
    } else {
        println!(
            "\nOK: {files} file(s) ({}) passed full BLAKE3 verification in {secs:.2} s ({spd:.1} MB/s)",
            fmt_bytes(bytes)
        );
    }
    Ok(())
}

fn action_repair(lang: Lang) -> Result<()> {
    println!(
        "\n{}",
        lang.t(
            "--- 修復損壞封存檔（Reed-Solomon）---",
            "--- Repair Damaged Archive (Reed-Solomon) ---"
        )
    );
    let Some(archive) = pick_archive_dialog(
        lang,
        lang.t("XCE - 選擇損壞的封存檔", "XCE - Select Damaged Archive to Repair"),
    ) else {
        println!("{}", lang.t("已取消。", "Cancelled."));
        return Ok(());
    };
    let default_name = format!(
        "{}.repaired.{DEFAULT_EXT}",
        archive
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "archive".to_string())
    );
    let default_dir = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));

    println!(
        "{}",
        lang.t(
            "正在開啟儲存對話框選擇修復後輸出位置...",
            "Opening Save dialog for repaired archive..."
        )
    );
    let Some(mut out) = FileDialog::new()
        .set_title(lang.t("XCE - 儲存修復後封存檔", "XCE - Save Repaired Archive As"))
        .set_directory(&default_dir)
        .set_file_name(&default_name)
        .add_filter("XCE Archive", &[DEFAULT_EXT])
        .save_file()
    else {
        println!("{}", lang.t("已取消。", "Cancelled."));
        return Ok(());
    };
    if out.extension().is_none() {
        out.set_extension(DEFAULT_EXT);
    }

    let (repaired_shards, main_len, files) = repair_and_verify(&archive, &out)?;
    if lang == Lang::ZhTw {
        println!(
            "\n修復並驗證完成：已重建 {repaired_shards} 個損壞分片，主體大小 {}（共 {files} 個檔案）\n  -> {}",
            fmt_bytes(main_len),
            out.display()
        );
    } else {
        println!(
            "\nRepaired & verified: reconstructed {repaired_shards} corrupted shard(s), body {} ({files} file(s))\n  -> {}",
            fmt_bytes(main_len),
            out.display()
        );
    }
    Ok(())
}

pub fn run_interactive_menu() -> Result<()> {
    let mut lang = Lang::load();
    loop {
        print_banner(lang);
        println!(
            "{}",
            lang.t(
                &format!("  [1] 壓縮檔案 / 資料夾 -> .{DEFAULT_EXT}（開啟檔案總管）"),
                &format!("  [1] Pack files / folder -> .{DEFAULT_EXT} (File Explorer)"),
            )
        );
        println!(
            "{}",
            lang.t(
                &format!("  [2] 解壓縮 .{DEFAULT_EXT} 封存檔        （開啟檔案總管）"),
                &format!("  [2] Unpack .{DEFAULT_EXT} archive        (File Explorer)"),
            )
        );
        println!(
            "{}",
            lang.t(
                "  [3] 檢視封存檔內容             （開啟檔案總管）",
                "  [3] List archive contents         (File Explorer)"
            )
        );
        println!(
            "{}",
            lang.t(
                "  [4] 驗證完整性（BLAKE3）       （開啟檔案總管）",
                "  [4] Verify integrity (BLAKE3)     (File Explorer)"
            )
        );
        println!(
            "{}",
            lang.t(
                "  [5] 修復損壞封存檔（RS）       （開啟檔案總管）",
                "  [5] Repair damaged archive (RS)   (File Explorer)"
            )
        );
        println!(
            "{}",
            lang.t(
                "  [6] 切換語言（Switch to English）",
                "  [6] Language (切換至繁體中文)"
            )
        );
        println!("{}", lang.t("  [0] 離開", "  [0] Exit"));
        println!();
        println!(
            "{}",
            lang.t(
                &format!("  提示：執行 `{APP_NAME} --help` 可查看完整腳本化 CLI 參數。"),
                &format!("  Tip: Run `{APP_NAME} --help` for scriptable CLI flags."),
            )
        );
        println!();

        let choice = prompt(lang.t("請選擇功能 [0-6]：", "Select an option [0-6]: "))?;
        let res = match choice.as_str() {
            "1" => action_pack(lang),
            "2" => action_unpack(lang),
            "3" => action_list(lang),
            "4" => action_verify(lang),
            "5" => action_repair(lang),
            "6" => {
                lang.toggle();
                continue;
            }
            "0" | "q" | "quit" | "exit" => {
                println!("{}", lang.t("再見！", "Bye!"));
                break;
            }
            _ => {
                println!(
                    "{}",
                    lang.t("無效的選項，請輸入 0-6。", "Invalid selection. Please enter 0-6.")
                );
                continue;
            }
        };

        if let Err(err) = res {
            if lang == Lang::ZhTw {
                eprintln!("\n錯誤：{err:#}");
            } else {
                eprintln!("\nError: {err:#}");
            }
        }
        pause(lang);
    }
    Ok(())
}
