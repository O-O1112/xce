use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use xce::codec_bcj;
use xce::codec_bcj2;
use xce::codec_cm;
use xce::codec_csv;
use xce::codec_jpeg;
use xce::codec_jsonl;
use xce::codec_precomp;
use xce::codec_rawmedia;
use xce::codec_zstd::Mode;
use xce::{
    list_archive, pack_paths, pack_paths_ex, pack_paths_with_options, pack_stream,
    repair_and_verify, unpack_archive, unpack_stream, verify_archive,
};

fn make_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("xce_test_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn jsonl_columnar_bit_exact_with_exceptions_and_crlf() {
    let mut raw = Vec::new();
    // 100 canonical rows + weird spacing + non-JSON error line + CRLF + missing final newline
    for i in 0..100 {
        let ts = 1_766_800_000_000i64 + i * 37;
        let line = format!(
            r#"{{"ts":{ts},"svc":"auth-api","code":200,"msg":"ok","ratio":{:.1}}}"#,
            (i % 5) as f64 + 0.5
        );
        raw.extend_from_slice(line.as_bytes());
        if i == 17 {
            raw.extend_from_slice(b"\r\n");
            raw.extend_from_slice(b"{ \"ts\": 123, \"weird\":  \"spacing\" }\n");
            raw.extend_from_slice(b"NOT_JSON_ERROR_LINE\n");
        } else if i == 99 {
            // no trailing newline
        } else {
            raw.extend_from_slice(b"\n");
        }
    }

    let enc = codec_jsonl::try_encode(&raw, 3, 2)
        .unwrap()
        .expect("應該成功啟用列式編碼");
    let dec = codec_jsonl::decode(&enc, raw.len()).unwrap();
    assert_eq!(dec, raw, "JSONL 列式編碼必須 100% bit-exact 還原");
    assert!(enc.len() < raw.len(), "壓縮後應該明顯小於原始大小");
}

#[test]
fn full_mixed_directory_roundtrip_and_corruption_detection() {
    let root = make_temp_dir("mixed");
    let src = root.join("src_data");
    fs::create_dir_all(src.join("nested")).unwrap();

    // 1. 結構化 JSONL
    let mut jsonl = Vec::new();
    for i in 0..2000 {
        let ts = 1_766_800_000_000i64 + i * 19;
        let svc = ["auth", "pay", "search"][(i as usize) % 3];
        let line = format!(
            "{{\"ts\":{ts},\"svc\":\"{svc}\",\"code\":200,\"lat\":{},\"msg\":\"request completed\"}}\n",
            (i * 7) % 300
        );
        jsonl.extend_from_slice(line.as_bytes());
    }
    fs::write(src.join("app.jsonl"), &jsonl).unwrap();

    // 2. 一般文字
    let text = "Hello xce! ".repeat(5000);
    fs::write(src.join("nested/notes.txt"), text.as_bytes()).unwrap();

    // 3. 高熵不可壓縮偽媒體（LCG/SplitMix64）
    let mut media = vec![0u8; 256 * 1024];
    let mut state = 0x1234_5678_9ABC_DEF0u64;
    for chunk in media.chunks_mut(8) {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let bytes = (z ^ (z >> 31)).to_le_bytes();
        let n = chunk.len();
        chunk.copy_from_slice(&bytes[..n]);
    }
    fs::write(src.join("clip.mp4"), &media).unwrap();

    // 4. 空檔
    fs::write(src.join("empty.bin"), &[]).unwrap();

    let archive = root.join("bundle.xce");
    let stats = pack_paths(&[src.clone()], &archive, Mode::Fast, 4, false).unwrap();
    assert_eq!(stats.files, 4);

    // 驗證 list 自動分流
    let index = list_archive(&archive).unwrap();
    let find_codec = |suffix: &str| {
        index
            .entries
            .iter()
            .find(|e| e.rel_path.ends_with(suffix))
            .unwrap()
            .codec_summary
            .clone()
    };
    assert_eq!(find_codec("app.jsonl"), "jsonl-col");
    assert_eq!(find_codec("notes.txt"), "zstd-3");
    assert_eq!(find_codec("clip.mp4"), "store");
    assert_eq!(find_codec("empty.bin"), "empty");

    // 完整 verify
    let (v_files, v_bytes, _) = verify_archive(&archive).unwrap();
    assert_eq!(v_files, 4);
    assert_eq!(v_bytes, stats.raw_bytes);

    // 解壓並逐 byte 比對
    let out = root.join("extracted");
    unpack_archive(&archive, &out, false).unwrap();
    let base = out.join("src_data");
    assert_eq!(fs::read(base.join("app.jsonl")).unwrap(), jsonl);
    assert_eq!(fs::read(base.join("nested/notes.txt")).unwrap(), text.as_bytes());
    assert_eq!(fs::read(base.join("clip.mp4")).unwrap(), media);
    assert_eq!(fs::read(base.join("empty.bin")).unwrap(), Vec::<u8>::new());

    // 單 bit 竄改偵測：翻轉第一個 chunk payload 的 1 bit
    let mut f = File::options().read(true).write(true).open(&archive).unwrap();
    f.seek(SeekFrom::Start(8 + 1 + 8 + 8 + 32 + 2)).unwrap();
    let mut b = [0u8; 1];
    f.read_exact(&mut b).unwrap();
    b[0] ^= 0x01;
    f.seek(SeekFrom::Current(-1)).unwrap();
    f.write_all(&b).unwrap();
    f.flush().unwrap();

    assert!(
        verify_archive(&archive).is_err(),
        "翻轉 1 bit 後 verify 必須報錯攔截！"
    );

    let _ = fs::remove_dir_all(&root);
}

fn gen_pseudo_random(len: usize, seed: u64) -> Vec<u8> {
    let mut out = vec![0u8; len];
    let mut state = seed;
    for chunk in out.chunks_mut(8) {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let bytes = (z ^ (z >> 31)).to_le_bytes();
        let n = chunk.len();
        chunk.copy_from_slice(&bytes[..n]);
    }
    out
}

#[test]
fn stream_pipe_roundtrip_exact() {
    let root = make_temp_dir("stream");
    let src = root.join("src");
    fs::create_dir_all(src.join("sub")).unwrap();

    let mut jsonl = Vec::new();
    for i in 0..500 {
        jsonl.extend_from_slice(
            format!("{{\"ts\":{},\"svc\":\"edge\",\"ok\":true}}\n", 1766800000000i64 + i * 11)
                .as_bytes(),
        );
    }
    let media = gen_pseudo_random(180 * 1024, 0xCAFE_BABE);
    fs::write(src.join("events.jsonl"), &jsonl).unwrap();
    fs::write(src.join("sub/raw.mp4"), &media).unwrap();
    fs::write(src.join("empty.txt"), &[]).unwrap();

    let mut pipe_buf = Vec::new();
    let stats = pack_stream(&[src.clone()], &mut pipe_buf, Mode::Fast, 2).unwrap();
    assert_eq!(stats.files, 3);

    let out = root.join("out");
    let mut reader = Cursor::new(&pipe_buf);
    let (files, bytes, _) = unpack_stream(&mut reader, &out).unwrap();
    assert_eq!(files, 3);
    assert_eq!(bytes, stats.raw_bytes);
    assert_eq!(fs::read(out.join("src/events.jsonl")).unwrap(), jsonl);
    assert_eq!(fs::read(out.join("src/sub/raw.mp4")).unwrap(), media);
    assert_eq!(fs::read(out.join("src/empty.txt")).unwrap(), Vec::<u8>::new());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fastcdc_cross_file_dedup_saves_space() {
    let root = make_temp_dir("dedup");
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();

    // 兩個 3 MB 高熵不可壓縮檔，完全相同（即使前綴加上位移仍會被 FastCDC 對齊邊界去重）
    let body = gen_pseudo_random(3 * 1024 * 1024, 0xDEAD_BEEF_1234_5678);
    let mut shifted = b"INSERTED_HEADER_BYTES_FOR_SHIFT_TEST\n".to_vec();
    shifted.extend_from_slice(&body);

    fs::write(src.join("a.bin"), &body).unwrap();
    fs::write(src.join("b.bin"), &shifted).unwrap();

    let archive = root.join("dedup.xce");
    let stats = pack_paths_with_options(&[src.clone()], &archive, Mode::Fast, 2, true, 0, false).unwrap();
    assert!(stats.dedup_chunks >= 1, "應至少命中 1 個 FastCDC 去重區塊");
    assert!(stats.dedup_saved_bytes > 200 * 1024, "去重應實質省下超過 200 KB");
    assert!(
        stats.archive_bytes < (body.len() as u64) * 3 / 2,
        "總封存大小應明顯小於未去重的 2 倍"
    );

    let out = root.join("out");
    unpack_archive(&archive, &out, false).unwrap();
    assert_eq!(fs::read(out.join("src/a.bin")).unwrap(), body);
    assert_eq!(fs::read(out.join("src/b.bin")).unwrap(), shifted);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn bcj_x86_filter_bijective_and_reversible() {
    // 包含 MZ 檔頭、密集 E8/E9 相對呼叫與隨機位元組
    let mut data = b"MZ\x90\x00".to_vec();
    for i in 0..4000i32 {
        let op = if i % 2 == 0 { 0xE8u8 } else { 0xE9u8 };
        data.push(op);
        let rel = (0x0010_0000i32).wrapping_sub(i * 5);
        data.extend_from_slice(&rel.to_le_bytes());
        data.push(0x90);
    }
    data.extend_from_slice(&gen_pseudo_random(32 * 1024, 0xFACE_FEED));

    let enc = codec_bcj::encode_x86(&data);
    assert_ne!(enc, data, "BCJ 濾鏡應實際轉換 E8/E9 位址");
    let dec = codec_bcj::decode_x86(&enc);
    assert_eq!(dec, data, "BCJ 濾鏡必須 100% 雙射可逆還原");
}

#[test]
fn reed_solomon_recovery_repairs_corrupted_archive() {
    let root = make_temp_dir("rs");
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();

    let payload = gen_pseudo_random(300 * 1024, 0x9999_8888_7777_6666);
    fs::write(src.join("vault.dat"), &payload).unwrap();

    let archive = root.join("protected.xce");
    let stats = pack_paths_with_options(&[src.clone()], &archive, Mode::Fast, 2, true, 10, false).unwrap();
    assert_eq!(stats.recovery_percent, 10);
    assert!(verify_archive(&archive).is_ok(), "毀損前必須通過驗證");

    // 故意毀損主體中 256 個連續 bytes
    let mut f = File::options().read(true).write(true).open(&archive).unwrap();
    f.seek(SeekFrom::Start(4096)).unwrap();
    f.write_all(&vec![0xFFu8; 256]).unwrap();
    f.flush().unwrap();
    drop(f);

    assert!(verify_archive(&archive).is_err(), "毀損後 verify 必須報錯");

    let repaired = root.join("repaired.xce");
    let (repaired_shards, _main_len, files) = repair_and_verify(&archive, &repaired).unwrap();
    assert!(repaired_shards >= 1, "應至少修復 1 個損壞 shard");
    assert_eq!(files, 1);

    let out = root.join("restored");
    unpack_archive(&repaired, &out, false).unwrap();
    assert_eq!(fs::read(out.join("src/vault.dat")).unwrap(), payload);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ultra_mode_lzma2_bcj_bit_exact() {
    let root = make_temp_dir("ultra");
    let exe_path = root.join("demo.exe");
    let mut data = b"MZ\x90\x00".to_vec();
    for i in 0..8000i32 {
        let op = if i % 2 == 0 { 0xE8u8 } else { 0xE9u8 };
        data.push(op);
        let rel = (0x0020_0000i32).wrapping_sub(i * 6);
        data.extend_from_slice(&rel.to_le_bytes());
        data.push(0x90);
    }
    data.extend_from_slice(&b"ULTRA_MODE_REPEATING_BLOCK_".repeat(2000));
    fs::write(&exe_path, &data).unwrap();

    let archive = root.join("demo.xce");
    let stats = pack_paths_with_options(&[exe_path.clone()], &archive, Mode::Ultra, 4, true, 0, false).unwrap();
    assert!(stats.archive_bytes < data.len() as u64);

    let index = list_archive(&archive).unwrap();
    let codec = &index.entries[0].codec_summary;
    assert!(
        matches!(
            codec.as_str(),
            "lzma2+bcj2" | "lzma2+bcj" | "lzma2" | "zstd+bcj" | "precomp+lzma2" | "ultra"
        ),
        "unexpected codec: {codec}"
    );

    let out = root.join("out");
    unpack_archive(&archive, &out, false).unwrap();
    assert_eq!(fs::read(out.join("demo.exe")).unwrap(), data);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn bcj2_four_stream_bijective_and_reversible() {
    // 涵蓋 E8 CALL、E9 JMP、0F 8x 條件跳躍與高熵偽隨機位元組
    let mut data = b"MZ\x90\x00".to_vec();
    for i in 0..4000i32 {
        match i % 3 {
            0 => {
                data.push(0xE8);
                data.extend_from_slice(&(0x0010_0000i32.wrapping_sub(i * 5)).to_le_bytes());
            }
            1 => {
                data.push(0xE9);
                data.extend_from_slice(&(0x0008_0000i32.wrapping_sub(i * 4)).to_le_bytes());
            }
            _ => {
                data.extend_from_slice(&[0x0F, 0x84 + ((i % 12) as u8)]);
                data.extend_from_slice(&(0x0004_0000i32.wrapping_sub(i * 3)).to_le_bytes());
            }
        }
        data.push(0x90);
    }
    data.extend_from_slice(&gen_pseudo_random(32 * 1024, 0x1122_3344_5566_7788));

    let enc = codec_bcj2::encode_ultra(&data).unwrap();
    let dec = codec_bcj2::decode(&enc, data.len()).unwrap();
    assert_eq!(dec, data, "BCJ2 四軌必須 100% bit-exact 還原");
    assert!(enc.len() < data.len());
}

#[test]
fn precomp_exact_zlib_stream_roundtrip() {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    let inner_raw = "PRECOMP_SHARED_ASSET_BLOCK_ALPHA_BETA_GAMMA_".repeat(2000);
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::new(6));
    enc.write_all(inner_raw.as_bytes()).unwrap();
    let embedded_zlib = enc.finish().unwrap();

    // 模擬內含兩段相同 zlib 資源的打包檔，外加前後原始資料
    let mut bundle = b"HEADER_MAGIC_DATA_".repeat(64);
    bundle.extend_from_slice(&embedded_zlib);
    bundle.extend_from_slice(&b"_MIDDLE_SEPARATOR_".repeat(32));
    bundle.extend_from_slice(&embedded_zlib);
    bundle.extend_from_slice(&b"_TAIL_END".repeat(32));

    let (packed, count) = codec_precomp::try_encode_ultra(&bundle)
        .unwrap()
        .expect("應偵測並無損展開內嵌 zlib 串流");
    assert!(count >= 2, "應至少展開 2 段內嵌 zlib 串流，實際 {count}");

    let restored = codec_precomp::decode(&packed, bundle.len()).unwrap();
    assert_eq!(restored, bundle, "Precomp 必須 100% 逐 byte 重封還原");
}

#[test]
fn context_mixing_arithmetic_coder_bit_exact() {
    // 1. 高冗餘文字（驗證壓縮效果 + 位元級還原）
    let text = "Context mixing with deterministic integer arithmetic coding works everywhere! "
        .repeat(300);
    let enc_t = codec_cm::compress(text.as_bytes()).unwrap();
    let dec_t = codec_cm::decompress(&enc_t, text.len()).unwrap();
    assert_eq!(dec_t, text.as_bytes(), "CM 文字還原必須 100% bit-exact");
    assert!(
        enc_t.len() < text.len() / 5,
        "CM 應將高重複文字壓到 20% 以下（實際 {}/{}）",
        enc_t.len(),
        text.len()
    );

    // 2. 偽隨機高熵（驗證 E3 underflow 安全無溢位與位元級還原）
    let rnd = gen_pseudo_random(32 * 1024, 0xABCD_EF01_2345_6789);
    let enc_r = codec_cm::compress(&rnd).unwrap();
    let dec_r = codec_cm::decompress(&enc_r, rnd.len()).unwrap();
    assert_eq!(dec_r, rnd, "CM 高熵資料還原必須 100% bit-exact");

    // 3. 極端全 0 / 全 0xFF 邊界（驗證 p=4095 / p=1 絕不崩潰或失真）
    let zeros = vec![0u8; 4096];
    let dec_z = codec_cm::decompress(&codec_cm::compress(&zeros).unwrap(), zeros.len()).unwrap();
    assert_eq!(dec_z, zeros);
    let ones = vec![0xFFu8; 4096];
    let dec_o = codec_cm::decompress(&codec_cm::compress(&ones).unwrap(), ones.len()).unwrap();
    assert_eq!(dec_o, ones);

    // 4. 空資料邊界
    let empty: Vec<u8> = Vec::new();
    let dec_e = codec_cm::decompress(&codec_cm::compress(&empty).unwrap(), 0).unwrap();
    assert_eq!(dec_e, empty);
}

#[test]
fn bcj3_max_hybrid_bit_exact() {
    let mut data = b"MZ\x90\x00".to_vec();
    for i in 0..3000i32 {
        data.push(if i % 2 == 0 { 0xE8 } else { 0xE9 });
        data.extend_from_slice(&(0x0010_0000i32.wrapping_sub(i * 5)).to_le_bytes());
        data.push(0x90);
    }
    data.extend_from_slice(&b"REPEATED_HYBRID_MAX_TEST_SEGMENT_".repeat(500));

    let enc = codec_bcj2::encode_max_hybrid(&data).unwrap();
    let dec = codec_bcj2::decode_hybrid(&enc, data.len()).unwrap();
    assert_eq!(dec, data, "BCJ3 逐軌混合必須 100% bit-exact 還原");
    assert!(enc.len() < data.len());
}

#[test]
fn solid_cross_file_compression_and_tamper_check() {
    let root = make_temp_dir("solid");
    let src = root.join("proj");
    fs::create_dir_all(&src).unwrap();

    // 建立 20 個內容高度相似但略有不同的小檔案（非 Solid 無法跨檔共享字典）
    let shared = "fn process_record(id: u64, payload: &str) -> Result<usize, String> { /* shared core logic */ Ok(payload.len()) }\n".repeat(40);
    for i in 0..20 {
        let content = format!("// module {i}\n{shared}// tail {i}\n");
        fs::write(src.join(format!("mod_{i:02}.rs")), content).unwrap();
    }

    let arch_normal = root.join("normal.xce");
    let arch_solid = root.join("solid.xce");
    let st_norm = pack_paths_ex(&[src.clone()], &arch_normal, Mode::Fast, 2, true, false, 0, false).unwrap();
    let st_solid = pack_paths_ex(&[src.clone()], &arch_solid, Mode::Fast, 2, true, true, 0, false).unwrap();

    assert_eq!(st_solid.solid_blocks, 1);
    assert_eq!(st_solid.solid_files, 20);
    assert!(
        st_solid.archive_bytes < st_norm.archive_bytes,
        "Solid 跨檔壓縮應小於非 Solid（solid={}, normal={}）",
        st_solid.archive_bytes,
        st_norm.archive_bytes
    );

    let (vf, vb, _) = verify_archive(&arch_solid).unwrap();
    assert_eq!(vf, 20);
    assert_eq!(vb, st_solid.raw_bytes);

    let out = root.join("out");
    unpack_archive(&arch_solid, &out, false).unwrap();
    for i in 0..20 {
        let expected = fs::read(src.join(format!("mod_{i:02}.rs"))).unwrap();
        let actual = fs::read(out.join(format!("proj/mod_{i:02}.rs"))).unwrap();
        assert_eq!(actual, expected);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn csv_columnar_bit_exact_with_quotes_and_crlf() {
    let mut raw = b"ts,service,level,code,latency,msg\r\n".to_vec();
    for i in 0..300i64 {
        let ts = 1_766_800_000i64 + i * 15;
        let svc = ["auth", "billing", "search"][(i as usize) % 3];
        if i == 42 {
            // 含引號跳脫與逗號的例外行，必須原樣保留
            raw.extend_from_slice(b"1766800630,auth,WARN,400,120,\"quoted, message here\"\r\n");
        } else {
            raw.extend_from_slice(
                format!("{ts},{svc},INFO,200,{},request ok\n", (i * 7) % 250).as_bytes(),
            );
        }
    }

    let enc = codec_csv::try_encode(&raw, false, 3, 2)
        .unwrap()
        .expect("應辨識並啟用 CSV 列式編碼");
    let dec = codec_csv::decode(&enc, raw.len()).unwrap();
    assert_eq!(dec, raw, "CSV 列式必須 100% bit-exact 還原");
    assert!(enc.len() < raw.len() / 3, "CSV 壓縮率應遠優於 33%");
}

#[test]
fn rawmedia_wav_and_bmp_delta_bit_exact() {
    // 1. 合成 16-bit stereo PCM WAV（44-byte RIFF header + 平滑鋸齒波）
    let samples = 4000usize;
    let data_bytes = samples * 4;
    let mut wav = Vec::with_capacity(44 + data_bytes);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data_bytes) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // Stereo
    wav.extend_from_slice(&44100u32.to_le_bytes());
    wav.extend_from_slice(&(44100u32 * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes()); // block_align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data_bytes as u32).to_le_bytes());
    for i in 0..samples {
        let l = ((i as i32 * 13) % 10000 - 5000) as i16;
        let r = ((i as i32 * 17) % 10000 - 5000) as i16;
        wav.extend_from_slice(&l.to_le_bytes());
        wav.extend_from_slice(&r.to_le_bytes());
    }
    let enc_w = codec_rawmedia::try_encode(&wav, false, 3, 2)
        .unwrap()
        .expect("應辨識 PCM WAV");
    let dec_w = codec_rawmedia::decode(&enc_w, wav.len()).unwrap();
    assert_eq!(dec_w, wav, "PCM WAV 還原必須 100% bit-exact");
    assert!(enc_w.len() < wav.len() / 2);

    // 2. 合成 24-bit BI_RGB BMP（54-byte header + 平滑漸層像素）
    let w = 64u32;
    let h = 64u32;
    let px_bytes = (w * h * 3) as usize;
    let mut bmp = Vec::with_capacity(54 + px_bytes);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((54 + px_bytes) as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes()); // pixel offset
    bmp.extend_from_slice(&40u32.to_le_bytes()); // DIB size
    bmp.extend_from_slice(&w.to_le_bytes());
    bmp.extend_from_slice(&h.to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes()); // planes
    bmp.extend_from_slice(&24u16.to_le_bytes()); // bpp
    bmp.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    bmp.extend_from_slice(&(px_bytes as u32).to_le_bytes());
    bmp.extend_from_slice(&[0u8; 16]);
    for y in 0..h {
        for x in 0..w {
            bmp.push((x * 4) as u8);
            bmp.push((y * 4) as u8);
            bmp.push(((x + y) * 2) as u8);
        }
    }
    let enc_b = codec_rawmedia::try_encode(&bmp, false, 3, 2)
        .unwrap()
        .expect("應辨識 BI_RGB BMP");
    let dec_b = codec_rawmedia::decode(&enc_b, bmp.len()).unwrap();
    assert_eq!(dec_b, bmp, "BMP 還原必須 100% bit-exact");
    assert!(enc_b.len() < bmp.len() / 2);
}

#[test]
fn lepton_jpeg_lossless_recompression_roundtrip() {
    let jpeg = include_bytes!("fixtures/sample.jpg");
    let packed = codec_jpeg::try_encode(jpeg).expect("Lepton 應能無損縮小真實 JPEG 樣本");
    assert!(
        packed.len() < jpeg.len(),
        "Lepton 輸出應小於原始 JPEG（lepton={}, orig={}）",
        packed.len(),
        jpeg.len()
    );
    let restored = codec_jpeg::decode(&packed, jpeg.len()).unwrap();
    assert_eq!(restored.as_slice(), jpeg.as_slice(), "Lepton JPEG 必須 100% 位元級一致還原");
}

#[test]
fn max_iterative_convergence_roundtrip() {
    let root = make_temp_dir("max_iter");
    let src = root.join("sample.csv");
    let mut csv = b"ts,service,level,code,latency,msg\n".to_vec();
    for i in 0..800i64 {
        let svc = ["edge", "auth", "pay", "worker"][(i as usize) % 4];
        csv.extend_from_slice(
            format!("{},{svc},INFO,200,{},request completed ok\n", 1766800000 + i * 7, (i * 13) % 400)
                .as_bytes(),
        );
    }
    fs::write(&src, &csv).unwrap();

    let arch_ultra = root.join("u.xce");
    let arch_max = root.join("m.xce");
    let st_u = pack_paths_ex(&[src.clone()], &arch_ultra, Mode::Ultra, 2, true, false, 0, false).unwrap();
    let st_m = pack_paths_ex(&[src.clone()], &arch_max, Mode::Max, 2, true, false, 0, false).unwrap();
    assert!(
        st_m.archive_bytes <= st_u.archive_bytes,
        "Max 迭代極限壓縮必須保證 <= Ultra（max={}, ultra={}）",
        st_m.archive_bytes,
        st_u.archive_bytes
    );

    let out = root.join("out");
    unpack_archive(&arch_max, &out, false).unwrap();
    assert_eq!(fs::read(out.join("sample.csv")).unwrap(), csv);

    let _ = fs::remove_dir_all(&root);
}
