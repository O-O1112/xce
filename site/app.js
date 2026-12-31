(() => {
  const I18N = {
    zh: {
      toggle: "English",
      nav_bench: "實測數據",
      nav_sim: "傳檔模擬器",
      nav_wb: "線上體驗台",
      nav_feat: "核心特色",
      nav_dl: "下載",
      hero_eyebrow: "100% 純 Rust · 零外部執行檔 · 100% 位元級無損",
      hero_title: "壓到極限，點開秒用，<br />而且完全守住你的隱私。",
      hero_sub: "XCE 結合智慧檔案分派、多區塊並行 LZMA2/BCJ2、App Freezer 應用冷凍庫、XChaCha20-Poly1305 加密保險箱與主流格式解壓，提供原生 Windows 11 Fluent 桌面版與零上傳瀏覽器體驗台。",
      cta_download: "下載最新版本",
      cta_try: "免安裝線上試用",
      cta_star: "給我們 Star",
      hero_trust: "支援 Windows / Linux / macOS · 繁體中文 / English 雙語切換 · MIT 開源授權",
      m1_label: "enwik9（1.00 GB 維基百科 XML）",
      m1_note: "壓縮率 21.98% · 比官方 ZIP 小 102.83 MB",
      m4_left: "加密 + 防壞軌",
      m4_right: "主流格式解壓",
      bench_title: "本機 Release 實測數據",
      bench_sub: "所有數據皆於 Ryzen 7 5800H（16 執行緒 / 15.3 GB RAM）實機量測，100% 通過 BLAKE3 與 SHA-256 驗證。",
      th_target: "測試標靶",
      th_orig: "原始大小",
      th_out: "壓後大小",
      th_ratio: "壓縮率",
      th_mode: "模式 / 策略",
      th_time: "耗時",
      sim_title: "「A 傳 B 總耗時」互動模擬器",
      sim_sub: "根據實測 enwik9 壓縮率與速度，即時估算「A 壓縮 ＋ 網路傳輸 ＋ B 解壓」哪一檔最快。",
      sim_bw: "固定網路頻寬",
      sim_size: "模擬檔案大小",
      wb_title: "零上傳瀏覽器體驗台（Zero-Upload Workbench）",
      wb_sub: "所有運算 100% 在你的裝置瀏覽器內完成，檔案絕對不會上傳至任何伺服器。目前支援智慧體檢、Shannon 熵值、SHA-256 驗證與本地 GZIP 壓縮／解壓；完整原生 .xce WebAssembly 核心將於下一階段接入。",
      wb_drop_title: "拖拉任意檔案到此處，或點擊選擇檔案",
      wb_drop_hint: "完全本機運算 · 零雲端上傳 · 單檔建議 ≤ 100 MB（大檔請用桌面版 xce-gui）",
      wb_fname: "檔案名稱",
      wb_size: "原始大小",
      wb_class: "智慧分類",
      wb_entropy: "Shannon 熵值",
      wb_btn_pack: "瀏覽器本地 GZIP 壓縮",
      wb_btn_unpack: "解壓此 .gz 檔案",
      wb_btn_dl: "下載結果檔",
      wb_btn_reset: "清除",
      feat_title: "為什麼不是又一個 ZIP 工具？",
      feat_sub: "從壓縮演算法、防壞軌修復到隨點即解應用冷凍庫，專為現代效能與隱私設計。",
      f1_t: "智慧精準分派 + Solid",
      f1_d: "自動辨識 JPEG、JSONL、CSV、WAV/BMP 與 x86 執行檔，直通最適合管線；Solid 合併相似小檔共用字典，專案資料夾再省 27%。",
      f2_t: "App Freezer 應用冷凍庫",
      f2_d: "把中小型綠色軟體冷凍成 .xce，雙擊桌面捷徑無黑窗秒解啟動；內建 LRU 智慧快取、Overlay 存檔保護與外部程序衝突防呆。",
      f3_t: "軍事級加密保險箱",
      f3_d: "採用 Argon2id + XChaCha20-Poly1305 AEAD 與 zeroize，同時隱藏檔名清單與檔案數，可與 Reed-Solomon 恢復記錄併用。",
      f4_t: "主流格式統一解壓",
      f4_d: "內建 .zip（含密碼）、.7z（AES-256）、.tar / .gz / .zst / .xz 與選配 .rar 唯讀解壓與檢視，全程套用 Zip Slip 防護。",
      dl_title: "下載 XCE 桌面版與 CLI",
      dl_sub: "正在向 GitHub 同步最新 Release 資訊...",
      dl_win_d: "含 Win11 Fluent 桌面版（xce-gui.exe）與命令列版（xce.exe），免管理員註冊 .xce 檔案關聯。",
      dl_lin_d: "純靜態高效能 Rust 建置，內建 --stream 管線模式，輕鬆整合伺服器備份腳本。",
      dl_mac_d: "專為 Apple Silicon 原生編譯，零外部相依性，支援完整加密與格式解壓。",
      dl_btn: "立即下載",
      sup_title: "開源免費，也歡迎支持與商業合作",
      sup_desc: "XCE 核心採用 MIT 授權完全免費。如果你的團隊想將 XCE 的 FastCDC 增量去重與 BCJ2/LZMA2 整合進遊戲更新器、備份系統，或期待數位簽章 Pro 版，歡迎透過 GitHub Issues / Discussions 聯繫。",
      sup_contact: "回報 / 商業洽詢",
      foot_spec: "格式規格書",
      leg_pack: "A 壓縮",
      leg_net: "網路傳輸",
      leg_unpack: "B 解壓",
      fastest: "最快"
    },
    en: {
      toggle: "繁體中文",
      nav_bench: "Benchmarks",
      nav_sim: "Simulator",
      nav_wb: "Online Tool",
      nav_feat: "Features",
      nav_dl: "Download",
      hero_eyebrow: "100% Pure Rust · Zero External Binaries · Bit-Exact Lossless",
      hero_title: "Compress to the limit.<br />Launch in a click. Stay private.",
      hero_sub: "XCE combines Smart Routing, parallel multi-chunk LZMA2/BCJ2, App Freezer (click-to-launch portable apps), XChaCha20-Poly1305 encrypted vaults, and mainstream format extraction — with a Win11 Fluent GUI and zero-upload web workbench.",
      cta_download: "Download Latest",
      cta_try: "Try Online (No Install)",
      cta_star: "Star on GitHub",
      hero_trust: "Windows / Linux / macOS · Traditional Chinese & English · MIT License",
      m1_label: "enwik9 (1.00 GB Wikipedia XML)",
      m1_note: "21.98% ratio · 102.83 MB smaller than official ZIP",
      m4_left: "Vault + Recovery",
      m4_right: "Format Support",
      bench_title: "Local Release Benchmarks",
      bench_sub: "Measured on Ryzen 7 5800H (16T, 15.3 GB RAM). Every archive passed full BLAKE3 & SHA-256 verification.",
      th_target: "Target",
      th_orig: "Original",
      th_out: "Output",
      th_ratio: "Ratio",
      th_mode: "Mode / Codec",
      th_time: "Time",
      sim_title: "A-to-B Total Transfer Time Simulator",
      sim_sub: "Powered by measured enwik9 ratios and throughput — estimate total (pack + transfer + unpack) time at any bandwidth.",
      sim_bw: "Fixed Bandwidth",
      sim_size: "Simulated File Size",
      wb_title: "Zero-Upload Browser Workbench",
      wb_sub: "100% local in-browser processing — your files never leave your device. Supports smart classification, Shannon entropy, SHA-256, and native GZIP pack/unpack; full .xce WebAssembly support is planned next.",
      wb_drop_title: "Drop any file here, or click to browse",
      wb_drop_hint: "100% local · Zero cloud upload · Recommended ≤ 100 MB (use xce-gui for huge files)",
      wb_fname: "File Name",
      wb_size: "Original Size",
      wb_class: "Smart Class",
      wb_entropy: "Shannon Entropy",
      wb_btn_pack: "Compress to GZIP Locally",
      wb_btn_unpack: "Extract this .gz",
      wb_btn_dl: "Download Result",
      wb_btn_reset: "Clear",
      feat_title: "Why not just another ZIP tool?",
      feat_sub: "From specialized codecs and Reed-Solomon recovery to click-to-launch app freezing, built for speed and privacy.",
      f1_t: "Smart Routing + Solid",
      f1_d: "Detects JPEG, JSONL, CSV, WAV/BMP, and x86 binaries automatically; Solid grouping saves an extra 27% on source folders.",
      f2_t: "App Freezer",
      f2_d: "Freeze portable apps into compact .xce files and launch via zero-flash shortcuts with LRU cache, overlay saves, and conflict guards.",
      f3_t: "Encrypted Vault",
      f3_d: "Argon2id + XChaCha20-Poly1305 AEAD + zeroize hides filenames and file count — fully compatible with Reed-Solomon recovery.",
      f4_t: "Universal Extraction",
      f4_d: "Inspect & extract .zip, .7z (AES-256), .tar/.gz/.zst/.xz, and optional .rar with Zip Slip protection everywhere.",
      dl_title: "Download XCE Desktop & CLI",
      dl_sub: "Syncing latest release from GitHub...",
      dl_win_d: "Includes Win11 Fluent GUI (xce-gui.exe) and CLI (xce.exe) with zero-admin .xce association.",
      dl_lin_d: "Fast static Rust binaries with --stream piping for server backups.",
      dl_mac_d: "Native Apple Silicon build with zero external dependencies.",
      dl_btn: "Download",
      sup_title: "Free & Open Source — Support or Collaborate",
      sup_desc: "XCE core is MIT-licensed and free. Interested in integrating FastCDC delta patching into game updaters, backup pipelines, or a code-signed Pro build? Reach out via GitHub Issues or Discussions.",
      sup_contact: "Feedback / Business",
      foot_spec: "Format Spec",
      leg_pack: "A Pack",
      leg_net: "Transfer",
      leg_unpack: "B Unpack",
      fastest: "Fastest"
    }
  };

  let lang = localStorage.getItem("xce_site_lang") || "zh";
  let simSizeGb = 1;
  let selectedFile = null;
  let lastBlobUrl = null;

  const fmtBytes = (b) => {
    const u = ["B", "KB", "MB", "GB"];
    let v = b, i = 0;
    while (v >= 1000 && i < u.length - 1) { v /= 1000; i++; }
    return i === 0 ? `${b} B` : `${v.toFixed(2)} ${u[i]}`;
  };

  const fmtSecs = (s) => {
    if (s < 60) return `${s.toFixed(1)} s`;
    const m = Math.floor(s / 60);
    const rem = s - m * 60;
    return `${m}m ${rem.toFixed(0)}s`;
  };

  function applyLang() {
    const dict = I18N[lang];
    document.documentElement.lang = lang === "zh" ? "zh-Hant" : "en";
    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const k = el.getAttribute("data-i18n");
      if (dict[k]) el.innerHTML = dict[k];
    });
    document.getElementById("lang-toggle").textContent = dict.toggle;
    renderSimulator();
  }

  // Simulator based on measured enwik9 (1 GB) ratios & speeds
  const SIM_MODES = [
    { name: "No Compression", ratio: 1.00, packMBs: 10000, unpackMBs: 10000 },
    { name: "XCE Fast (Zstd-3)", ratio: 0.3206, packMBs: 100.5, unpackMBs: 572.5 },
    { name: "Official ZIP", ratio: 0.3226, packMBs: 36.0, unpackMBs: 260.0 },
    { name: "XCE Balanced (Zstd-9)", ratio: 0.2950, packMBs: 29.6, unpackMBs: 520.0 },
    { name: "XCE Ultra (LZMA2 ×4)", ratio: 0.2198, packMBs: 3.77, unpackMBs: 95.0 }
  ];

  function renderSimulator() {
    const bw = Number(document.getElementById("bw-slider").value);
    document.getElementById("bw-readout").textContent = `${bw} MB/s`;
    const totalMB = simSizeGb * 1000;
    const rows = SIM_MODES.map((m) => {
      const pack = totalMB / m.packMBs;
      const transfer = (totalMB * m.ratio) / bw;
      const unpack = totalMB / m.unpackMBs;
      return { ...m, pack, transfer, unpack, total: pack + transfer + unpack };
    });
    const maxTotal = Math.max(...rows.map((r) => r.total));
    const best = rows.reduce((a, b) => (a.total < b.total ? a : b));
    const dict = I18N[lang];

    const html = rows.map((r) => {
      const wP = (r.pack / maxTotal) * 100;
      const wN = (r.transfer / maxTotal) * 100;
      const wU = (r.unpack / maxTotal) * 100;
      const isBest = r.name === best.name;
      return `
        <div class="sim-row">
          <div class="sim-name">${r.name} ${isBest ? `<span class="win-pill">${dict.fastest}</span>` : ""}</div>
          <div class="sim-track" title="${dict.leg_pack}: ${fmtSecs(r.pack)} | ${dict.leg_net}: ${fmtSecs(r.transfer)} | ${dict.leg_unpack}: ${fmtSecs(r.unpack)}">
            <div class="seg-pack" style="width:${wP.toFixed(2)}%"></div>
            <div class="seg-net" style="width:${wN.toFixed(2)}%"></div>
            <div class="seg-unpack" style="width:${wU.toFixed(2)}%"></div>
          </div>
          <div class="sim-total ${isBest ? "green" : ""}">${fmtSecs(r.total)}</div>
        </div>
      `;
    }).join("") + `
      <div class="sim-legend">
        <span><i style="background:#38bdf8"></i>${dict.leg_pack}</span>
        <span><i style="background:#6366f1"></i>${dict.leg_net}</span>
        <span><i style="background:#22c55e"></i>${dict.leg_unpack}</span>
      </div>`;

    document.getElementById("sim-results").innerHTML = html;
    const savedVsRaw = Math.max(0, rows[0].total - best.total);
    document.getElementById("sim-winner").textContent =
      lang === "zh"
        ? `在 ${bw} MB/s、${simSizeGb} GB 條件下，最快方案為「${best.name}」（總計 ${fmtSecs(best.total)}，比不壓縮省下 ${fmtSecs(savedVsRaw)}）。低頻寬選 Ultra，高頻寬選 Fast。`
        : `At ${bw} MB/s (${simSizeGb} GB), "${best.name}" wins at ${fmtSecs(best.total)} total — saving ${fmtSecs(savedVsRaw)} vs uncompressed. Use Ultra for slow links and Fast for high bandwidth.`;
  }

  // Zero-upload browser workbench
  function calcEntropy(bytes) {
    if (!bytes.length) return 0;
    const freq = new Uint32Array(256);
    for (let i = 0; i < bytes.length; i++) freq[bytes[i]]++;
    let h = 0;
    for (let i = 0; i < 256; i++) {
      if (freq[i] === 0) continue;
      const p = freq[i] / bytes.length;
      h -= p * Math.log2(p);
    }
    return h;
  }

  function classifySample(name, bytes, entropy) {
    const lower = name.toLowerCase();
    if (bytes.length >= 4 && bytes[0] === 0x58 && bytes[1] === 0x43 && bytes[2] === 0x45 && bytes[3] === 0x01) {
      return "XCE Archive (.xce)";
    }
    if (bytes.length >= 3 && bytes[0] === 0xFF && bytes[1] === 0xD8 && bytes[2] === 0xFF) return "Jpeg (lepton_jpeg)";
    if (bytes.length >= 2 && bytes[0] === 0x4D && bytes[1] === 0x5A) return "X86Binary (BCJ2+LZMA2)";
    if (bytes.length >= 4 && bytes[0] === 0x7F && bytes[1] === 0x45 && bytes[2] === 0x4C && bytes[3] === 0x46) return "X86Binary (ELF)";
    if (lower.endsWith(".jsonl") || lower.endsWith(".ndjson")) return "StructuredJsonl (JCL1)";
    if (lower.endsWith(".csv") || lower.endsWith(".tsv")) return "Csv (CSV1)";
    if (lower.endsWith(".wav") || lower.endsWith(".bmp")) return "RawMediaBmpWav (RMD1)";
    if (entropy >= 7.8) return "HighEntropy (Store)";
    return "General (Zstd/LZMA2)";
  }

  async function inspectFile(file) {
    selectedFile = file;
    document.getElementById("wb-output").classList.remove("hidden");
    document.getElementById("wb-download").classList.add("hidden");
    document.getElementById("wb-result").textContent = "";
    document.getElementById("wb-name").textContent = file.name;
    document.getElementById("wb-size").textContent = fmtBytes(file.size);
    document.getElementById("wb-hash").textContent = lang === "zh" ? "計算中..." : "Hashing...";

    const sampleBuf = await file.slice(0, 65536).arrayBuffer();
    const sample = new Uint8Array(sampleBuf);
    const h = calcEntropy(sample);
    const cls = classifySample(file.name, sample, h);
    document.getElementById("wb-class").textContent = cls;
    document.getElementById("wb-entropy").textContent = `${h.toFixed(2)} / 8.00`;
    document.getElementById("entropy-fill").style.width = `${Math.min(100, (h / 8) * 100)}%`;

    let advice;
    if (cls.startsWith("XCE Archive")) {
      advice = lang === "zh"
        ? "偵測到原生 .xce 封存檔。瀏覽器 WebAssembly 原生讀寫核心規劃於下一版推出；目前請使用 xce-gui 檢視、解壓或驗證。"
        : "Native .xce archive detected. Browser WASM support is planned next; please use xce-gui to inspect, unpack, or verify today.";
    } else if (h >= 7.8) {
      advice = lang === "zh"
        ? "高熵檔案（可能已壓縮或加密）。建議直接用 Fast 或 Store，避免白費 CPU 時間。"
        : "High-entropy data (already compressed or encrypted). Fast/Store mode is recommended to avoid wasted CPU.";
    } else if (h < 5.5) {
      advice = lang === "zh"
        ? "重複度極高！桌面版 XCE Ultra / Solid 可壓出驚人的體積縮減。"
        : "Highly redundant data! Desktop XCE Ultra / Solid will achieve dramatic size reduction.";
    } else {
      advice = lang === "zh"
        ? "一般可壓縮資料：急傳選 Fast，極限封存選 Ultra。"
        : "Compressible data: pick Fast for quick transfers, or Ultra for archival size.";
    }
    document.getElementById("wb-advice").textContent = advice;

    const isGz = file.name.toLowerCase().endsWith(".gz");
    document.getElementById("btn-gz-unpack").classList.toggle("hidden", !isGz);

    if (file.size <= 150 * 1000 * 1000 && crypto.subtle) {
      const fullBuf = await file.arrayBuffer();
      const digest = await crypto.subtle.digest("SHA-256", fullBuf);
      const hex = [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
      document.getElementById("wb-hash").textContent = hex;
    } else {
      document.getElementById("wb-hash").textContent = lang === "zh" ? "檔案較大（>150 MB），建議使用桌面版計算 BLAKE3" : "File >150 MB — use desktop XCE for BLAKE3";
    }
  }

  async function runGzip(mode) {
    if (!selectedFile) return;
    if (typeof CompressionStream === "undefined") {
      document.getElementById("wb-result").textContent = lang === "zh"
        ? "目前瀏覽器不支援 CompressionStream API。"
        : "Your browser does not support CompressionStream API.";
      return;
    }
    const t0 = performance.now();
    const stream = mode === "pack"
      ? selectedFile.stream().pipeThrough(new CompressionStream("gzip"))
      : selectedFile.stream().pipeThrough(new DecompressionStream("gzip"));
    const blob = await new Response(stream).blob();
    const secs = (performance.now() - t0) / 1000;

    if (lastBlobUrl) URL.revokeObjectURL(lastBlobUrl);
    lastBlobUrl = URL.createObjectURL(blob);
    const dl = document.getElementById("wb-download");
    dl.href = lastBlobUrl;
    dl.download = mode === "pack"
      ? `${selectedFile.name}.gz`
      : selectedFile.name.replace(/\.gz$/i, "") || "extracted.bin";
    dl.classList.remove("hidden");

    const ratio = selectedFile.size ? ((blob.size / selectedFile.size) * 100).toFixed(2) : "100.00";
    document.getElementById("wb-result").textContent = lang === "zh"
      ? (mode === "pack"
          ? `完成！${fmtBytes(selectedFile.size)} → ${fmtBytes(blob.size)}（${ratio}%），耗時 ${secs.toFixed(2)} 秒（完全本地運算、零上傳）。`
          : `解壓完成！輸出 ${fmtBytes(blob.size)}，耗時 ${secs.toFixed(2)} 秒（完全本地運算）。`)
      : (mode === "pack"
          ? `Done! ${fmtBytes(selectedFile.size)} → ${fmtBytes(blob.size)} (${ratio}%) in ${secs.toFixed(2)} s (100% local, zero upload).`
          : `Extracted! Output ${fmtBytes(blob.size)} in ${secs.toFixed(2)} s (100% local).`);
  }

  // Fetch latest GitHub Release assets dynamically
  async function loadLatestRelease() {
    try {
      const res = await fetch("https://api.github.com/repos/O-O1112/xce/releases/latest");
      if (!res.ok) return;
      const data = await res.json();
      if (data.tag_name) {
        document.getElementById("nav-version").textContent = data.tag_name;
        document.getElementById("dl-meta").textContent =
          lang === "zh"
            ? `最新版本 ${data.tag_name} · 直連 GitHub Releases 官方建置檔`
            : `Latest release ${data.tag_name} · Direct from GitHub Releases`;
      }
      for (const a of data.assets || []) {
        if (a.name.includes("windows")) {
          document.getElementById("dl-win-btn").href = a.browser_download_url;
          document.getElementById("dl-win-size").textContent = `${a.name} (${fmtBytes(a.size)})`;
        } else if (a.name.includes("linux")) {
          document.getElementById("dl-lin-btn").href = a.browser_download_url;
          document.getElementById("dl-lin-size").textContent = `${a.name} (${fmtBytes(a.size)})`;
        } else if (a.name.includes("apple-darwin")) {
          document.getElementById("dl-mac-btn").href = a.browser_download_url;
          document.getElementById("dl-mac-size").textContent = `${a.name} (${fmtBytes(a.size)})`;
        }
      }
    } catch (_) {
      document.getElementById("dl-meta").textContent =
        lang === "zh"
          ? "無法即時取得 API（可直接點擊下方前往 GitHub Releases 下載最新版）。"
          : "Live API unavailable — click below to download directly from GitHub Releases.";
    }
  }

  // Bind UI
  document.getElementById("lang-toggle").addEventListener("click", () => {
    lang = lang === "zh" ? "en" : "zh";
    localStorage.setItem("xce_site_lang", lang);
    applyLang();
  });

  document.getElementById("bw-slider").addEventListener("input", renderSimulator);
  document.querySelectorAll(".seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll(".seg-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      simSizeGb = Number(btn.dataset.size);
      renderSimulator();
    });
  });

  const dropZone = document.getElementById("drop-zone");
  const fileInput = document.getElementById("file-input");
  dropZone.addEventListener("click", () => fileInput.click());
  dropZone.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") { e.preventDefault(); fileInput.click(); }
  });
  ["dragenter", "dragover"].forEach((ev) => {
    dropZone.addEventListener(ev, (e) => { e.preventDefault(); dropZone.classList.add("dragover"); });
  });
  ["dragleave", "drop"].forEach((ev) => {
    dropZone.addEventListener(ev, (e) => { e.preventDefault(); dropZone.classList.remove("dragover"); });
  });
  dropZone.addEventListener("drop", (e) => {
    if (e.dataTransfer.files[0]) inspectFile(e.dataTransfer.files[0]);
  });
  fileInput.addEventListener("change", () => {
    if (fileInput.files[0]) inspectFile(fileInput.files[0]);
  });
  document.getElementById("btn-gz-pack").addEventListener("click", () => runGzip("pack"));
  document.getElementById("btn-gz-unpack").addEventListener("click", () => runGzip("unpack"));
  document.getElementById("btn-wb-reset").addEventListener("click", () => {
    selectedFile = null;
    fileInput.value = "";
    document.getElementById("wb-output").classList.add("hidden");
    if (lastBlobUrl) { URL.revokeObjectURL(lastBlobUrl); lastBlobUrl = null; }
  });

  applyLang();
  loadLatestRelease();
})();
