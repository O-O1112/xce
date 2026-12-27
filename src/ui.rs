use std::io::{self, Write};
use std::path::PathBuf;

use anyhow::Result;
use rfd::FileDialog;

use xce::codec_zstd::{auto_mode_for_bandwidth, default_threads, Mode};
use xce::constants::{APP_NAME, DEFAULT_EXT};
use xce::{
    is_stream_archive, list_archive, pack_paths_budgeted, repair_and_verify, unpack_archive,
    unpack_stream, verify_archive,
};

use crate::fmt_bytes;

fn print_banner() {
    println!();
    println!("============================================================");
    println!("   XCE v{}  -  eXtreme Compression Engine", env!("CARGO_PKG_VERSION"));
    println!("   Portable Pure-Rust Adaptive Compressor (.{DEFAULT_EXT})");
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

fn pause() {
    let _ = prompt("\nPress Enter to return to the menu...");
}

fn pick_archive_dialog(title: &str) -> Option<PathBuf> {
    println!("Opening File Explorer: {title}...");
    FileDialog::new()
        .set_title(title)
        .add_filter("XCE Archive", &[DEFAULT_EXT])
        .add_filter("All Files", &["*"])
        .pick_file()
}

fn action_pack() -> Result<()> {
    println!("\n--- Pack Files / Folder ---");
    println!("  [1] Pick file(s) via File Explorer (multi-select)");
    println!("  [2] Pick folder via File Explorer");
    println!("  [3] Enter / drag-and-drop path manually");
    let src_choice = prompt_default("Source", "1")?;

    let inputs: Vec<PathBuf> = match src_choice.as_str() {
        "1" => {
            println!("Opening File Explorer to select file(s)...");
            match FileDialog::new()
                .set_title("XCE - Select File(s) to Pack")
                .pick_files()
            {
                Some(list) if !list.is_empty() => list,
                _ => {
                    println!("Cancelled.");
                    return Ok(());
                }
            }
        }
        "2" => {
            println!("Opening File Explorer to select a folder...");
            match FileDialog::new()
                .set_title("XCE - Select Folder to Pack")
                .pick_folder()
            {
                Some(dir) => vec![dir],
                None => {
                    println!("Cancelled.");
                    return Ok(());
                }
            }
        }
        _ => {
            let raw = prompt("Input file or folder path: ")?;
            if raw.is_empty() {
                println!("Cancelled.");
                return Ok(());
            }
            let p = PathBuf::from(raw);
            if !p.exists() {
                println!("Error: path does not exist: {}", p.display());
                return Ok(());
            }
            vec![p]
        }
    };

    println!("Selected {} item(s):", inputs.len());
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

    println!("\nOpening Save dialog for output archive...");
    let out_path = match FileDialog::new()
        .set_title("XCE - Save Archive As")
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
            println!("Cancelled.");
            return Ok(());
        }
    };

    println!("\nSelect compression strength (weaker=faster, stronger=smaller):");
    println!("  [1] Fast     (Zstd-3, fastest, best for quick transfer)");
    println!("  [2] Balanced (Zstd-9, good ratio & speed)");
    println!("  [3] Extreme  (Zstd-19, smaller, moderate speed)");
    println!("  [4] Ultra    (Parallel LZMA2-9e / BCJ2 / Zstd-22 LDM / Precomp)");
    println!("  [5] Max      (Parallel Ultra + safe Context Mixing, slowest, max ratio)");
    println!("  [6] Auto     (pick fastest mode for target bandwidth)");
    let mode_choice = prompt_default("Strength", "1")?;
    let chosen_mode = match mode_choice.as_str() {
        "2" => Mode::Balanced,
        "3" => Mode::Extreme,
        "4" => Mode::Ultra,
        "5" => Mode::Max,
        "6" => {
            let bw_s = prompt_default("Target bandwidth in MB/s", "10")?;
            let bw: f64 = bw_s.parse::<f64>().unwrap_or(10.0).max(0.01);
            let m = auto_mode_for_bandwidth(bw);
            println!("Auto-selected mode: {}", m.label());
            m
        }
        _ => Mode::Fast,
    };

    let time_budget: u64 = if chosen_mode == Mode::Max {
        let tb_s = prompt_default("Max time budget in seconds (0 = auto-stop at limit)", "0")?;
        tb_s.parse::<u64>().unwrap_or(0)
    } else {
        0
    };
    let enable_solid = prompt_yes_no("Enable Solid cross-file compression (smaller for folders)?", false)?;
    let enable_dedup = prompt_yes_no("Enable FastCDC cross-file deduplication?", true)?;
    let rec_s = prompt_default("Reed-Solomon recovery record % (0 to disable, 1-50)", "0")?;
    let recovery: u8 = rec_s.parse::<u8>().unwrap_or(0).min(50);
    let threads = default_threads();

    println!("\nPacking...");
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
    println!(
        "  Codecs   : {}",
        stats
            .codec_counts
            .iter()
            .map(|(k, v)| format!("{k} x{v}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

fn action_unpack() -> Result<()> {
    println!("\n--- Unpack Archive ---");
    let Some(archive) = pick_archive_dialog("XCE - Select Archive to Unpack") else {
        println!("Cancelled.");
        return Ok(());
    };
    println!("Selected archive: {}", archive.display());

    println!("Opening File Explorer to choose destination folder...");
    let start_dir = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let Some(out_dir) = FileDialog::new()
        .set_title("XCE - Select Destination Folder")
        .set_directory(&start_dir)
        .pick_folder()
    else {
        println!("Cancelled.");
        return Ok(());
    };

    println!("\nUnpacking to {} ...", out_dir.display());
    let (files, bytes, secs) = if is_stream_archive(&archive).unwrap_or(false) {
        let mut r = io::BufReader::new(std::fs::File::open(&archive)?);
        unpack_stream(&mut r, &out_dir)?
    } else {
        unpack_archive(&archive, &out_dir, true)?
    };
    let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
    println!(
        "\nExtracted & BLAKE3-verified {files} file(s) ({}) in {secs:.2} s ({spd:.1} MB/s)\n  -> {}",
        fmt_bytes(bytes),
        out_dir.display()
    );
    Ok(())
}

fn action_list() -> Result<()> {
    println!("\n--- List Archive Contents ---");
    let Some(archive) = pick_archive_dialog("XCE - Select Archive to Inspect") else {
        println!("Cancelled.");
        return Ok(());
    };
    let index = list_archive(&archive)?;
    println!("Created by: {}", index.created_with);
    println!(
        "{:<12} {:>12} {:>12} {:>8}  {}",
        "CODEC", "ORIGINAL", "STORED", "RATIO", "PATH"
    );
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
    println!(
        "Total: {} file(s) | {} -> {} ({total_r:.2}%)",
        index.entries.len(),
        fmt_bytes(sum_raw),
        fmt_bytes(sum_comp)
    );
    Ok(())
}

fn action_verify() -> Result<()> {
    println!("\n--- Verify Archive Integrity ---");
    let Some(archive) = pick_archive_dialog("XCE - Select Archive to Verify") else {
        println!("Cancelled.");
        return Ok(());
    };
    let (files, bytes, secs) = verify_archive(&archive)?;
    let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
    println!(
        "\nOK: {files} file(s) ({}) passed full BLAKE3 verification in {secs:.2} s ({spd:.1} MB/s)",
        fmt_bytes(bytes)
    );
    Ok(())
}

fn action_repair() -> Result<()> {
    println!("\n--- Repair Damaged Archive (Reed-Solomon) ---");
    let Some(archive) = pick_archive_dialog("XCE - Select Damaged Archive to Repair") else {
        println!("Cancelled.");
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

    println!("Opening Save dialog for repaired archive...");
    let Some(mut out) = FileDialog::new()
        .set_title("XCE - Save Repaired Archive As")
        .set_directory(&default_dir)
        .set_file_name(&default_name)
        .add_filter("XCE Archive", &[DEFAULT_EXT])
        .save_file()
    else {
        println!("Cancelled.");
        return Ok(());
    };
    if out.extension().is_none() {
        out.set_extension(DEFAULT_EXT);
    }

    let (repaired_shards, main_len, files) = repair_and_verify(&archive, &out)?;
    println!(
        "\nRepaired & verified: reconstructed {repaired_shards} corrupted shard(s), body {} ({files} file(s))\n  -> {}",
        fmt_bytes(main_len),
        out.display()
    );
    Ok(())
}

pub fn run_interactive_menu() -> Result<()> {
    loop {
        print_banner();
        println!("  [1] Pack files / folder -> .{DEFAULT_EXT} (File Explorer)");
        println!("  [2] Unpack .{DEFAULT_EXT} archive        (File Explorer)");
        println!("  [3] List archive contents         (File Explorer)");
        println!("  [4] Verify integrity (BLAKE3)     (File Explorer)");
        println!("  [5] Repair damaged archive (RS)   (File Explorer)");
        println!("  [0] Exit");
        println!();
        println!("  Tip: Run `{APP_NAME} --help` for scriptable CLI flags.");
        println!();

        let choice = prompt("Select an option [0-5]: ")?;
        let res = match choice.as_str() {
            "1" => action_pack(),
            "2" => action_unpack(),
            "3" => action_list(),
            "4" => action_verify(),
            "5" => action_repair(),
            "0" | "q" | "quit" | "exit" => {
                println!("Bye!");
                break;
            }
            _ => {
                println!("Invalid selection. Please enter 0-5.");
                continue;
            }
        };

        if let Err(err) = res {
            eprintln!("\nError: {err:#}");
        }
        pause();
    }
    Ok(())
}
