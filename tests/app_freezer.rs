use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use xce::app_freezer::{
    app_runtime_state, cache_status, clear_app_cache, evict_lru_cache, find_external_conflicts,
    freeze_app, has_active_process_in_dir, has_overlay_data, prepare_app_cache, save_cache_config,
    sync_overlay_and_prune, AppPaths, AppRuntimeState, CacheConfig, FreezeOptions,
};
use xce::codec_zstd::Mode;
use xce::{list_archive, verify_archive};

fn make_temp_dir(tag: &str) -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("xce_freezer_test_{tag}_{ts}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn app_freezer_overlay_and_cold_restore() {
    let root = make_temp_dir("overlay");
    let paths = AppPaths::from_root(root.join("state"));
    let app_dir = root.join("MyTool");
    fs::create_dir_all(app_dir.join("data")).unwrap();

    #[cfg(target_os = "windows")]
    let entry_name = "mytool.exe";
    #[cfg(not(target_os = "windows"))]
    let entry_name = "mytool";

    fs::write(app_dir.join(entry_name), b"MZ-dummy-binary-payload-repeat-repeat-repeat").unwrap();
    fs::write(app_dir.join("config.ini"), b"theme=dark\n").unwrap();
    fs::write(app_dir.join("data").join("old.tmp"), b"remove-me\n").unwrap();

    let out_xce = root.join("MyTool.xce");
    let rec = freeze_app(
        &paths,
        &app_dir,
        &out_xce,
        FreezeOptions {
            name: Some("MyTool".to_string()),
            entry_exe_rel: entry_name.to_string(),
            default_args: vec!["--flag".to_string()],
            mode: Mode::Balanced,
            solid: true,
            overlay_save: true,
            create_shortcut_in: None,
            show_progress: false,
        },
    )
    .unwrap();

    // ArchiveIndex.app 正確寫入且完整 BLAKE3 驗證通過
    let idx = list_archive(&out_xce).unwrap();
    let app_meta = idx.app.expect("ArchiveIndex.app must exist");
    assert_eq!(app_meta.name, "MyTool");
    assert_eq!(app_meta.entry_exe, format!("MyTool/{entry_name}"));
    assert_eq!(app_meta.default_args, vec!["--flag"]);
    let (files, _, _) = verify_archive(&out_xce).unwrap();
    assert_eq!(files, 3);
    assert_eq!(app_runtime_state(&paths, &rec.id), AppRuntimeState::Frozen);

    // 首次冷啟動解壓
    let (cache_dir, _, warm1) = prepare_app_cache(&paths, &out_xce, false).unwrap();
    assert!(!warm1);
    assert_eq!(app_runtime_state(&paths, &rec.id), AppRuntimeState::Cached);

    // 模擬 App 執行期間：修改 config.ini、新增 save.json、刪除 data/old.tmp
    let cached_app = cache_dir.join("MyTool");
    fs::write(cached_app.join("config.ini"), b"theme=light\nlang=zh-TW\n").unwrap();
    fs::write(cached_app.join("save.json"), b"{\"level\":42}").unwrap();
    fs::remove_file(cached_app.join("data").join("old.tmp")).unwrap();

    // 結束後同步 Overlay 並清空快取
    sync_overlay_and_prune(&paths, &rec.id, true).unwrap();
    assert_eq!(app_runtime_state(&paths, &rec.id), AppRuntimeState::Frozen);
    assert!(has_overlay_data(&paths, &rec.id));

    // 再次冷啟動：必須完整還原修改、新增與刪除狀態
    let (cache_dir2, _, warm2) = prepare_app_cache(&paths, &out_xce, false).unwrap();
    assert!(!warm2);
    let restored = cache_dir2.join("MyTool");
    assert_eq!(
        fs::read(restored.join("config.ini")).unwrap(),
        b"theme=light\nlang=zh-TW\n"
    );
    assert_eq!(
        fs::read(restored.join("save.json")).unwrap(),
        b"{\"level\":42}"
    );
    assert!(!restored.join("data").join("old.tmp").exists());

    // 再開一次應命中熱快取
    let (_, _, warm3) = prepare_app_cache(&paths, &out_xce, false).unwrap();
    assert!(warm3);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn external_conflict_and_cache_process_tracking() {
    let cache_dir = PathBuf::from(r"C:\Users\demo\AppData\Local\xce\run_cache\gemini-123");
    let running = vec![
        r"C:\Users\demo\AppData\Local\Google\Gemini\app-1.29.3\GeminiAppLauncher.exe".to_string(),
        r"C:\Users\demo\AppData\Local\xce\run_cache\gemini-123\Gemini\app-1.29.3\Gemini.exe".to_string(),
        r"C:\Windows\System32\cmd.exe".to_string(),
    ];
    let candidates = vec![
        "Gemini.exe".to_string(),
        "GeminiAppLauncher.exe".to_string(),
        "cmd.exe".to_string(),
    ];

    let conflicts = find_external_conflicts(&running, &cache_dir, &candidates);
    assert_eq!(conflicts.len(), 1);
    assert!(conflicts[0].contains("GeminiAppLauncher.exe"));

    // 確認不會誤判快取內的自己
    assert!(has_active_process_in_dir(&running, &cache_dir));
    assert!(!has_active_process_in_dir(
        &[r"C:\Users\demo\AppData\Local\Google\Gemini\Gemini.exe".to_string()],
        &cache_dir
    ));
}

#[test]
fn lru_eviction_skips_locked_and_preserves_overlay() {
    let root = make_temp_dir("lru");
    let paths = AppPaths::from_root(root.join("state"));
    let cfg = CacheConfig {
        max_cache_bytes: 1500,
        max_age_days: 30,
    };
    save_cache_config(&paths, &cfg).unwrap();

    // 建立 3 個快取目錄：app_old（最舊）、app_locked（鎖定中）、app_new（最新）
    for (id, size, ts, locked) in [
        ("app_old", 1000usize, 100u64, false),
        ("app_locked", 1000usize, 50u64, true),
        ("app_new", 1000usize, 9999999999u64, false),
    ] {
        let d = paths.cache_dir_for(id);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("payload.bin"), vec![42u8; size]).unwrap();
        fs::write(
            d.join(".xce_stamp.json"),
            format!(
                "{{\"archive_size\":1,\"archive_mtime_secs\":null,\"last_access_secs\":{ts},\"baseline\":{{}}}}"
            ),
        )
        .unwrap();
        if locked {
            fs::write(d.join(".xce_running.lock"), "1234").unwrap();
        }
    }

    // 放入一個 app_old 的 Overlay 存檔，驗證 LRU 不得刪除它
    let ov_file = paths.overlay_dir_for("app_old").join("files").join("save.dat");
    fs::create_dir_all(ov_file.parent().unwrap()).unwrap();
    fs::write(&ov_file, b"important-save").unwrap();

    let (removed, _freed) = evict_lru_cache(&paths, &cfg, None).unwrap();
    assert!(removed >= 1);
    assert!(!paths.cache_dir_for("app_old").exists(), "oldest unlocked cache must be evicted");
    assert!(paths.cache_dir_for("app_locked").exists(), "locked running cache must be kept");
    assert!(ov_file.exists(), "overlay save data must NEVER be deleted by LRU");

    // 鎖定中的快取手動清除也必須拒絕
    assert!(clear_app_cache(&paths, "app_locked").is_err());
    let st = cache_status(&paths);
    assert_eq!(st.active_apps, 1);

    let _ = fs::remove_dir_all(&root);
}
