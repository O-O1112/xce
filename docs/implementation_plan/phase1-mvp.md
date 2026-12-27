# xpack（暫名）Phase 1 MVP 實作計畫歸檔

與對話 Artifact `implementation_plan.md` 同步存檔：
- 目標：以 Rust 核心打造「1 + 3 智慧自適應」無損極限壓縮 CLI（`.xpk` v1 容器、BLAKE3 全區塊校驗、自動熵值分流、多執行緒 Zstd、位元級無損 JSONL 列式引擎）。
- 指令：`pack`、`unpack`、`list`、`verify`、`bench`。
- 後續：Phase 2（`--stream` 串流管線 + `--media-lossy` 4 版影音轉碼）；Phase 3（FastCDC 去重 + BCJ 濾鏡 + Reed-Solomon 恢復記錄）。
