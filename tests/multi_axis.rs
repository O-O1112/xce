use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use xce::codec_delta;
use xce::codec_ppmd;
use xce::codec_wrt;
use xce::codec_zstd::Mode;
use xce::{list_archive, pack_paths_budgeted, unpack_archive, verify_archive};

fn make_temp_dir(tag: &str) -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("xce_v060_{tag}_{ts}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn wrt_bijective_with_xml_utf8_and_escape_bytes() {
    let mut sample = Vec::new();
    for i in 0..400 {
        sample.extend_from_slice(
            format!(
                "<page><title>Compression Article {i}</title><text>The quick brown fox jumps over the lazy dog and Wikipedia XML compression.</text></page>\r\n"
            )
            .as_bytes(),
        );
    }
    // 故意混入保留跳脫 byte 0xFE / 0xFF 與罕見 UTF-8 中文
    sample.extend_from_slice(&[0xFE, 0xFF, 0x80, 0xC3, 0xA9]);
    sample.extend_from_slice("繁體中文無損驗證\n".as_bytes());
    sample.extend_from_slice(&[0xFE, 0x00, 0xFF, 0xFF]);

    let enc = codec_wrt::try_encode(&sample).expect("WRT should shrink repetitive XML");
    assert!(enc.len() < sample.len());
    let dec = codec_wrt::decode(&enc).unwrap();
    assert_eq!(dec, sample);
}

#[test]
fn ppmd7_roundtrip_and_tamper_check() {
    let text = "The statistical model PPMd excels at English Wikipedia XML text.\n".repeat(400);
    let comp = codec_ppmd::compress(text.as_bytes(), 8, 16).unwrap();
    assert!(comp.len() < text.len() / 10);
    let dec = codec_ppmd::decompress(&comp, text.len()).unwrap();
    assert_eq!(dec, text.as_bytes());
    assert!(codec_ppmd::decompress(&comp, text.len() + 1).is_err());
}

#[test]
fn binary_delta_handles_shifted_version_pair_and_ultra_archive() {
    // 建立兩份 128 KiB 模擬「新舊版本 DLL」，中間插入資料導致後半段位移！
    let mut base = Vec::with_capacity(140_000);
    for i in 0u32..35_000 {
        base.extend_from_slice(&i.wrapping_mul(2654435761).to_le_bytes());
    }
    let mut v2 = Vec::with_capacity(base.len() + 1200);
    v2.extend_from_slice(&base[..50_000]);
    v2.extend_from_slice(&[0xAA; 1024]); // 中間插入造成整段偏移位移
    v2.extend_from_slice(&base[50_000..]);

    let fp1 = codec_delta::fingerprint(&base);
    let fp2 = codec_delta::fingerprint(&v2);
    assert!(codec_delta::similarity(&fp1, &fp2) > 0.30);

    let delta = codec_delta::encode_delta(&base, &v2).unwrap();
    assert!(delta.len() < 4096, "delta should be tiny vs 140 KB file, got {}", delta.len());
    let restored = codec_delta::decode_delta(&base, &delta, v2.len()).unwrap();
    assert_eq!(restored, v2);

    // 端對端 Ultra 封存檔（含完全重複檔 + 位移雙版本檔）
    let root = make_temp_dir("delta_arch");
    let src = root.join("app_versions");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("engine_v1.bin"), &base).unwrap();
    fs::write(src.join("engine_v2.bin"), &v2).unwrap();
    fs::write(src.join("engine_v2_copy.bin"), &v2).unwrap();
    fs::write(src.join("engine_v1_copy.bin"), &base).unwrap();

    let arch = root.join("versions.xce");
    let stats = pack_paths_budgeted(&[src], &arch, Mode::Ultra, 4, true, true, 0, 0, false).unwrap();
    // 4 份總共 560 KB 的隨機雜湊資料（含 Delta 副本 dedup），壓後必須遠小於 200 KB！
    assert!(
        stats.archive_bytes < 200_000,
        "expected dedup+delta to crush 560 KB twin versions, got {} B",
        stats.archive_bytes
    );
    let idx = list_archive(&arch).unwrap();
    assert_eq!(idx.entries.len(), 4);
    assert!(
        idx.entries.iter().any(|e| e.delta_base.is_some()),
        "expected at least one Delta entry"
    );
    assert_eq!(verify_archive(&arch).unwrap().0, 4);

    let out = root.join("out");
    unpack_archive(&arch, &out, false).unwrap();
    assert_eq!(fs::read(out.join("app_versions/engine_v1.bin")).unwrap(), base);
    assert_eq!(fs::read(out.join("app_versions/engine_v2.bin")).unwrap(), v2);
    assert_eq!(fs::read(out.join("app_versions/engine_v2_copy.bin")).unwrap(), v2);
    assert_eq!(fs::read(out.join("app_versions/engine_v1_copy.bin")).unwrap(), base);

    let _ = fs::remove_dir_all(&root);
}
