mod ui;

use std::io::{BufReader, BufWriter};
use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

use xce::app_freezer::{
    self, app_runtime_state, cache_status, clear_all_caches, evict_lru_cache, freeze_app,
    has_overlay_data, load_cache_config, load_registry, run_app_with_options, AppPaths,
    AppRuntimeState, FreezeOptions,
};
use xce::codec_zstd::{auto_mode_for_bandwidth, default_threads, Mode};
use xce::constants::{APP_NAME, DEFAULT_EXT};
use xce::{
    assoc, is_stream_archive, list_archive, pack_paths_budgeted, pack_stream, repair_and_verify,
    unpack_archive, unpack_stream, verify_archive,
};

#[derive(Parser)]
#[command(
    name = APP_NAME,
    version,
    about = "Portable pure-Rust adaptive lossless compressor (Zstd + FastCDC + JSONL columnar + BCJ + Reed-Solomon). Run with no arguments for interactive menu."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Pack files or folders into an .xce archive
    Pack {
        /// One or more input files or directories
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Output archive path (use `-` with --stream to write to stdout)
        #[arg(short, long)]
        output: PathBuf,
        /// Compression mode (fast / balanced / extreme / ultra / max)
        #[arg(short, long, value_enum)]
        mode: Option<Mode>,
        /// Target network bandwidth in MB/s for auto mode selection
        #[arg(short, long)]
        bandwidth: Option<f64>,
        /// Compression worker threads (auto-detected up to 16)
        #[arg(short, long)]
        threads: Option<u32>,
        /// Disable FastCDC cross-file deduplication
        #[arg(long, default_value_t = false)]
        no_dedup: bool,
        /// Enable Solid cross-file compression (sort & merge similar files for smaller size)
        #[arg(long, default_value_t = false)]
        solid: bool,
        /// Optional time budget in seconds for Max iterative mode (0 = run until convergence)
        #[arg(long, default_value_t = 0)]
        time_budget: u64,
        /// Append pure-Rust Reed-Solomon recovery record % (1-50, default 0)
        #[arg(long, default_value_t = 0)]
        recovery: u8,
        /// Enable portable streaming mode (no seek required; pairs with `-o -`)
        #[arg(long, default_value_t = false)]
        stream: bool,
    },
    /// Unpack an .xce archive or stream with full BLAKE3 verification (auto-detects stream format)
    Unpack {
        /// Archive path (use `-` to read a stream from stdin)
        archive: PathBuf,
        /// Destination directory
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
        /// Force reading as portable stream format
        #[arg(long, default_value_t = false)]
        stream: bool,
    },
    /// List archive entries, sizes, and codecs used
    List {
        /// Archive path (.xce)
        archive: PathBuf,
    },
    /// Verify BLAKE3 integrity of every chunk and file in an archive
    Verify {
        /// Archive path (.xce)
        archive: PathBuf,
    },
    /// Repair a corrupted .xce archive using its Reed-Solomon recovery record
    Repair {
        /// Damaged archive path (.xce)
        archive: PathBuf,
        /// Output repaired archive path (.xce)
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Manage Windows global .xce file association and Explorer context menu (no admin required)
    Assoc {
        /// Register .xce double-click association and Explorer context menu (HKCU)
        #[arg(long, default_value_t = false)]
        install: bool,
        /// Remove .xce file association and Explorer context menu
        #[arg(long, default_value_t = false)]
        remove: bool,
        /// Also add the executable directory to the current user's PATH
        #[arg(long, default_value_t = false)]
        add_path: bool,
        /// Skip adding the generic right-click "Compress with XCE" menu on all files/folders
        #[arg(long, default_value_t = false)]
        no_context_menu: bool,
    },
    /// Freeze a portable app folder into a launchable .xce archive (App Freezer)
    Freeze {
        /// Portable app folder to freeze
        app_dir: PathBuf,
        /// Output .xce archive path
        #[arg(short, long)]
        output: PathBuf,
        /// Relative path to the entry executable inside app_dir
        #[arg(long)]
        entry: String,
        /// Display name (defaults to folder name)
        #[arg(long)]
        name: Option<String>,
        /// Compression mode (balanced / ultra; default ultra)
        #[arg(short, long, value_enum, default_value_t = Mode::Ultra)]
        mode: Mode,
        /// Disable Solid cross-file compression
        #[arg(long, default_value_t = false)]
        no_solid: bool,
        /// Disable Overlay differential save protection
        #[arg(long, default_value_t = false)]
        no_overlay: bool,
        /// Default arguments passed when launching the app
        #[arg(long = "arg")]
        default_args: Vec<String>,
        /// Create a Windows .lnk shortcut in the Desktop folder (or optional directory)
        #[arg(long)]
        shortcut: Option<Option<PathBuf>>,
    },
    /// Decompress (or reuse warm LRU cache) and launch a frozen .xce app
    Run {
        /// Frozen .xce app archive path
        archive: PathBuf,
        /// Immediately delete runtime cache after the app exits (overlay saves are kept)
        #[arg(long, default_value_t = false)]
        clean_on_exit: bool,
        /// Ignore external same-name process conflict check
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Extra arguments forwarded to the app after `--`
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// List frozen apps registered in the local App Freezer library
    Apps,
    /// Inspect, prune (LRU), or clear runtime cache (never deletes overlay save data)
    Cache {
        /// Show cache usage summary
        #[arg(long, default_value_t = false)]
        status: bool,
        /// Run LRU eviction using configured size/age limits
        #[arg(long, default_value_t = false)]
        prune: bool,
        /// Delete all unlocked runtime caches
        #[arg(long, default_value_t = false)]
        clear: bool,
    },
}

pub(crate) fn fmt_bytes(b: u64) -> String {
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

fn main() -> Result<()> {
    let cli = Cli::parse();
    let Some(command) = cli.command else {
        return ui::run_interactive_menu();
    };

    match command {
        Commands::Pack {
            inputs,
            output,
            mode,
            bandwidth,
            threads,
            no_dedup,
            solid,
            time_budget,
            recovery,
            stream,
        } => {
            let chosen_mode = mode
                .or_else(|| bandwidth.map(auto_mode_for_bandwidth))
                .unwrap_or(Mode::Fast);
            let n_threads = threads.unwrap_or_else(default_threads);
            let to_stdout = output.as_os_str() == "-";

            if stream || to_stdout {
                if recovery > 0 {
                    anyhow::bail!("--recovery is not supported in stream mode (--stream / -o -)");
                }
                if to_stdout {
                    let stdout = std::io::stdout();
                    let mut w = BufWriter::new(stdout.lock());
                    let stats = pack_stream(&inputs, &mut w, chosen_mode, n_threads)?;
                    let ratio = if stats.raw_bytes == 0 {
                        100.0
                    } else {
                        stats.comp_bytes as f64 / stats.raw_bytes as f64 * 100.0
                    };
                    eprintln!(
                        "Stream packed [{} | {n_threads}T]: {} file(s), {} -> {} ({ratio:.2}%), {:.2} s",
                        chosen_mode.label(),
                        stats.files,
                        fmt_bytes(stats.raw_bytes),
                        fmt_bytes(stats.comp_bytes),
                        stats.elapsed_secs
                    );
                } else {
                    let f = std::fs::File::create(&output)?;
                    let mut w = BufWriter::new(f);
                    let stats = pack_stream(&inputs, &mut w, chosen_mode, n_threads)?;
                    let arch = std::fs::metadata(&output)?.len();
                    let ratio = if stats.raw_bytes == 0 {
                        100.0
                    } else {
                        arch as f64 / stats.raw_bytes as f64 * 100.0
                    };
                    println!(
                        "Stream archive created [{} | {n_threads}T]: {} file(s), {} -> {} ({ratio:.2}%), {:.2} s",
                        chosen_mode.label(),
                        stats.files,
                        fmt_bytes(stats.raw_bytes),
                        fmt_bytes(arch),
                        stats.elapsed_secs
                    );
                }
                return Ok(());
            }

            let stats = pack_paths_budgeted(
                &inputs,
                &output,
                chosen_mode,
                n_threads,
                !no_dedup,
                solid,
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
            println!(
                "Packed [{} | {n_threads}T]: {} file(s)",
                chosen_mode.label(),
                stats.files
            );
            println!(
                "  Original : {}  ->  Archive: {} ({ratio:.2}%, payload {})",
                fmt_bytes(stats.raw_bytes),
                fmt_bytes(stats.archive_bytes),
                fmt_bytes(stats.comp_bytes)
            );
            if stats.solid_blocks > 0 {
                println!(
                    "  Solid    : merged {} file(s) into {} shared block(s)",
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
                println!(
                    "  Recovery : Reed-Solomon ~{}% attached (REC!)",
                    stats.recovery_percent
                );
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
            if output.extension().is_none() {
                println!("  Tip: use the .{DEFAULT_EXT} file extension.");
            }
        }
        Commands::Unpack {
            archive,
            output,
            stream,
        } => {
            let from_stdin = archive.as_os_str() == "-";
            let use_stream = stream || from_stdin || is_stream_archive(&archive).unwrap_or(false);
            let (files, bytes, secs) = if use_stream {
                if from_stdin {
                    let stdin = std::io::stdin();
                    let mut r = BufReader::new(stdin.lock());
                    unpack_stream(&mut r, &output)?
                } else {
                    let mut r = BufReader::new(std::fs::File::open(&archive)?);
                    unpack_stream(&mut r, &output)?
                }
            } else {
                unpack_archive(&archive, &output, true)?
            };
            let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
            println!(
                "Extracted & BLAKE3-verified {files} file(s) ({}) in {secs:.2} s ({spd:.1} MB/s) -> {}",
                fmt_bytes(bytes),
                output.display()
            );
        }
        Commands::List { archive } => {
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
        }
        Commands::Verify { archive } => {
            let (files, bytes, secs) = verify_archive(&archive)?;
            let spd = (bytes as f64 / 1e6) / secs.max(1e-6);
            println!(
                "OK: {files} file(s) ({}) passed full BLAKE3 verification in {secs:.2} s ({spd:.1} MB/s)",
                fmt_bytes(bytes)
            );
        }
        Commands::Repair { archive, output } => {
            let (repaired_shards, main_len, files) = repair_and_verify(&archive, &output)?;
            println!(
                "Repaired & verified: reconstructed {repaired_shards} corrupted shard(s), body {} ({files} file(s)) -> {}",
                fmt_bytes(main_len),
                output.display()
            );
        }
        Commands::Assoc {
            install,
            remove,
            add_path,
            no_context_menu,
        } => {
            if install && remove {
                anyhow::bail!("Use either --install or --remove, not both.");
            }
            if install {
                let msg = assoc::install(!no_context_menu, add_path)?;
                println!("{msg}");
            } else if remove {
                let msg = assoc::remove()?;
                println!("{msg}");
            } else {
                let st = assoc::status();
                println!("OS supported      : {}", st.supported);
                println!(".xce registered   : {}", st.registered);
                println!("In user PATH      : {}", st.in_user_path);
                if let Some(g) = st.gui_path {
                    println!("GUI executable    : {}", g.display());
                }
                if let Some(c) = st.cli_path {
                    println!("CLI executable    : {}", c.display());
                }
            }
        }
        Commands::Freeze {
            app_dir,
            output,
            entry,
            name,
            mode,
            no_solid,
            no_overlay,
            default_args,
            shortcut,
        } => {
            let paths = AppPaths::default_system();
            let create_shortcut_in = match shortcut {
                Some(Some(dir)) => Some(dir),
                Some(None) => app_freezer::desktop_dir(),
                None => None,
            };
            let rec = freeze_app(
                &paths,
                &app_dir,
                &output,
                FreezeOptions {
                    name,
                    entry_exe_rel: entry,
                    default_args,
                    mode,
                    solid: !no_solid,
                    overlay_save: !no_overlay,
                    create_shortcut_in,
                    show_progress: true,
                },
            )?;
            let ratio = if rec.raw_bytes == 0 {
                100.0
            } else {
                rec.archive_bytes as f64 / rec.raw_bytes as f64 * 100.0
            };
            println!("Frozen app registered: {} ({})", rec.name, rec.id);
            println!(
                "  Original : {}  ->  Archive: {} ({ratio:.2}%)",
                fmt_bytes(rec.raw_bytes),
                fmt_bytes(rec.archive_bytes)
            );
            println!("  Entry    : {}", rec.entry_exe);
            println!("  Overlay  : {}", if rec.overlay_save { "enabled" } else { "disabled" });
            if let Some(sc) = rec.shortcut_path {
                println!("  Shortcut : {}", sc.display());
            }
            println!("  Launch   : xce run \"{}\"", rec.archive_path.display());
        }
        Commands::Run {
            archive,
            clean_on_exit,
            force,
            args,
        } => {
            let paths = AppPaths::default_system();
            let (code, warm) = run_app_with_options(&paths, &archive, &args, clean_on_exit, force, true)?;
            println!(
                "App exited with code {code} ({} launch).",
                if warm { "warm cache" } else { "cold unpack" }
            );
            if code != 0 {
                std::process::exit(code);
            }
        }
        Commands::Apps => {
            let paths = AppPaths::default_system();
            let apps = load_registry(&paths);
            if apps.is_empty() {
                println!("No frozen apps yet. Try: xce freeze <app_dir> -o app.xce --entry app.exe");
                return Ok(());
            }
            println!(
                "{:<22} {:>10} {:>10} {:>8} {:<10} {}",
                "NAME", "ORIGINAL", "ARCHIVE", "SAVED", "STATE", "ARCHIVE PATH"
            );
            for a in apps {
                let saved = if a.raw_bytes == 0 {
                    0.0
                } else {
                    (1.0 - a.archive_bytes as f64 / a.raw_bytes as f64) * 100.0
                };
                let state = match app_runtime_state(&paths, &a.id) {
                    AppRuntimeState::Frozen => "frozen",
                    AppRuntimeState::Cached => "cached",
                    AppRuntimeState::Running => "running",
                };
                let ov = if has_overlay_data(&paths, &a.id) { "+" } else { "" };
                println!(
                    "{:<22} {:>10} {:>10} {:>7.1}% {:<10} {}",
                    a.name,
                    fmt_bytes(a.raw_bytes),
                    fmt_bytes(a.archive_bytes),
                    saved,
                    format!("{state}{ov}"),
                    a.archive_path.display()
                );
            }
        }
        Commands::Cache {
            status: _,
            prune,
            clear,
        } => {
            let paths = AppPaths::default_system();
            if clear {
                let (cnt, freed) = clear_all_caches(&paths)?;
                println!("Cleared {cnt} cache(s), freed {} (overlay saves kept).", fmt_bytes(freed));
            } else if prune {
                let cfg = load_cache_config(&paths);
                let (cnt, freed) = evict_lru_cache(&paths, &cfg, None)?;
                println!("LRU pruned {cnt} cache(s), freed {}.", fmt_bytes(freed));
            }
            let st = cache_status(&paths);
            println!(
                "Cache usage : {} / {} ({} app(s) cached, {} running, max age {} day(s))",
                fmt_bytes(st.total_bytes),
                fmt_bytes(st.max_cache_bytes),
                st.cached_apps,
                st.active_apps,
                st.max_age_days
            );
        }
    }
    Ok(())
}
