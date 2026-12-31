use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::write::GzEncoder;
use flate2::Compression;
use xce::codec_zstd::Mode;
use xce::crypto::ERR_PASSWORD_REQUIRED;
use xce::foreign::{extract_foreign, list_foreign, ForeignFormat};
use xce::{
    is_encrypted_archive, list_archive_with_password, pack_paths_full,
    repair_and_verify_with_password, unpack_archive_with_password, verify_archive_with_password,
};

fn make_temp_dir(tag: &str) -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("xce_v050_{tag}_{ts}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn encrypted_vault_hides_filenames_rejects_bad_pw_and_repairs_with_rs() {
    let root = make_temp_dir("enc");
    let src = root.join("secret_box");
    fs::create_dir_all(&src).unwrap();
    let secret_name = "top_secret_diary_999.txt";
    let payload = "這是機密內容！".repeat(400);
    fs::write(src.join(secret_name), payload.as_bytes()).unwrap();
    fs::write(src.join("notes.md"), b"hello encrypted xce solid world!").unwrap();

    let arch = root.join("vault.xce");
    let pw = "Correct-Horse-Battery-Staple!";
    pack_paths_full(
        &[src.clone()],
        &arch,
        Mode::Balanced,
        2,
        true,
        true,
        15, // 同時測試 Reed-Solomon 恢復記錄與加密相容性
        0,
        false,
        None,
        Some(pw),
    )
    .unwrap();

    assert!(is_encrypted_archive(&arch).unwrap());

    // 1. 檔名不得以明文出現在封存檔任何位元組中
    let raw_bytes = fs::read(&arch).unwrap();
    let raw_str = String::from_utf8_lossy(&raw_bytes);
    assert!(
        !raw_str.contains(secret_name),
        "encrypted archive must hide filenames!"
    );

    // 2. 未提供密碼必須回傳專屬提示
    let err_no_pw = list_archive_with_password(&arch, None).unwrap_err();
    assert!(err_no_pw.to_string().contains(ERR_PASSWORD_REQUIRED));

    // 3. 錯誤密碼必須拒絕
    assert!(list_archive_with_password(&arch, Some("wrong-pass")).is_err());
    assert!(verify_archive_with_password(&arch, Some("wrong-pass")).is_err());

    // 4. 正確密碼可列出、驗證、完整解壓
    let idx = list_archive_with_password(&arch, Some(pw)).unwrap();
    assert_eq!(idx.entries.len(), 2);
    let (v_files, _, _) = verify_archive_with_password(&arch, Some(pw)).unwrap();
    assert_eq!(v_files, 2);

    let out = root.join("out");
    unpack_archive_with_password(&arch, &out, false, Some(pw)).unwrap();
    assert_eq!(
        fs::read_to_string(out.join("secret_box").join(secret_name)).unwrap(),
        payload
    );

    // 5. 故意損壞主體加密區塊（避開 8B 檔頭 + 32B CryptoHeader 與尾端 REC! 校驗區）→ 驗證拒絕後以 RS 修復解密
    let mut damaged_bytes = raw_bytes.clone();
    let hit = 56;
    for b in &mut damaged_bytes[hit..hit + 32] {
        *b ^= 0xFF;
    }
    let damaged = root.join("vault_damaged.xce");
    fs::write(&damaged, &damaged_bytes).unwrap();
    assert!(verify_archive_with_password(&damaged, Some(pw)).is_err());

    let repaired = root.join("vault_repaired.xce");
    let (repaired_shards, _, verified_files) =
        repair_and_verify_with_password(&damaged, &repaired, Some(pw)).unwrap();
    assert!(repaired_shards >= 1);
    assert_eq!(verified_files, 2);

    let out2 = root.join("out_repaired");
    unpack_archive_with_password(&repaired, &out2, false, Some(pw)).unwrap();
    assert_eq!(
        fs::read_to_string(out2.join("secret_box").join(secret_name)).unwrap(),
        payload
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn foreign_zip_and_tar_gz_and_tar_zst_roundtrip() {
    let root = make_temp_dir("foreign");

    // ZIP
    let zip_path = root.join("sample.zip");
    {
        let f = File::create(&zip_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("dir/hello.txt", opts).unwrap();
        zw.write_all(b"Hello from ZIP!").unwrap();
        zw.finish().unwrap();
    }
    let (fmt, entries) = list_foreign(&zip_path, None).unwrap();
    assert_eq!(fmt, ForeignFormat::Zip);
    assert_eq!(entries.len(), 1);
    let zip_out = root.join("zip_out");
    let (_, n, _, _) = extract_foreign(&zip_path, &zip_out, None).unwrap();
    assert_eq!(n, 1);
    assert_eq!(
        fs::read(zip_out.join("dir").join("hello.txt")).unwrap(),
        b"Hello from ZIP!"
    );

    // TAR.GZ
    let tgz_path = root.join("sample.tar.gz");
    {
        let f = File::create(&tgz_path).unwrap();
        let enc = GzEncoder::new(f, Compression::default());
        let mut tw = tar::Builder::new(enc);
        let data = b"Hello from TAR.GZ!";
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(data.len() as u64);
        hdr.set_mode(0o644);
        hdr.set_cksum();
        tw.append_data(&mut hdr, "nested/msg.txt", &data[..]).unwrap();
        tw.finish().unwrap();
    }
    let (fmt_gz, entries_gz) = list_foreign(&tgz_path, None).unwrap();
    assert_eq!(fmt_gz, ForeignFormat::TarGz);
    assert_eq!(entries_gz.len(), 1);
    let tgz_out = root.join("tgz_out");
    extract_foreign(&tgz_path, &tgz_out, None).unwrap();
    assert_eq!(
        fs::read(tgz_out.join("nested").join("msg.txt")).unwrap(),
        b"Hello from TAR.GZ!"
    );

    // TAR.ZST
    let tzst_path = root.join("sample.tar.zst");
    {
        let f = File::create(&tzst_path).unwrap();
        let enc = zstd::stream::write::Encoder::new(f, 3).unwrap().auto_finish();
        let mut tw = tar::Builder::new(enc);
        let data = b"Hello from TAR.ZST!";
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(data.len() as u64);
        hdr.set_mode(0o644);
        hdr.set_cksum();
        tw.append_data(&mut hdr, "z/data.bin", &data[..]).unwrap();
        tw.finish().unwrap();
    }
    let tzst_out = root.join("tzst_out");
    let (fmt_zst, n_zst, _, _) = extract_foreign(&tzst_path, &tzst_out, None).unwrap();
    assert_eq!(fmt_zst, ForeignFormat::TarZst);
    assert_eq!(n_zst, 1);
    assert_eq!(
        fs::read(tzst_out.join("z").join("data.bin")).unwrap(),
        b"Hello from TAR.ZST!"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn foreign_zip_blocks_zip_slip() {
    let root = make_temp_dir("zipslip");
    let zip_path = root.join("evil.zip");
    {
        let f = File::create(&zip_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("../escape.txt", opts).unwrap();
        zw.write_all(b"evil").unwrap();
        zw.finish().unwrap();
    }
    let out = root.join("safe_out");
    assert!(
        extract_foreign(&zip_path, &out, None).is_err(),
        "Zip Slip traversal MUST be rejected"
    );
    assert!(!root.join("escape.txt").exists());
    let _ = fs::remove_dir_all(&root);
}
