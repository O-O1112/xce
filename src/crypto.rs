use std::io::{Read, Write};

use anyhow::{bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use zeroize::Zeroizing;

pub const CRYPTO_HEADER_LEN: usize = 32;
pub const KDF_ARGON2ID: u8 = 1;
pub const NONCE_LEN: usize = 24;
pub const DEFAULT_MEM_KIB: u32 = 65_536; // 64 MiB
pub const DEFAULT_ITERS: u32 = 3;
pub const DEFAULT_LANES: u32 = 1;

pub const ERR_PASSWORD_REQUIRED: &str = "此封存檔已加密，請提供密碼";

#[derive(Debug, Clone)]
pub struct CryptoHeader {
    pub kdf_id: u8,
    pub mem_kib: u32,
    pub iters: u32,
    pub lanes: u32,
    pub salt: [u8; 16],
}

impl CryptoHeader {
    pub fn generate_default() -> Result<Self> {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).map_err(|e| anyhow::anyhow!("產生隨機鹽值失敗：{e}"))?;
        Ok(Self {
            kdf_id: KDF_ARGON2ID,
            mem_kib: DEFAULT_MEM_KIB,
            iters: DEFAULT_ITERS,
            lanes: DEFAULT_LANES,
            salt,
        })
    }

    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<()> {
        w.write_all(&[self.kdf_id, 0, 0, 0])?;
        w.write_all(&self.mem_kib.to_le_bytes())?;
        w.write_all(&self.iters.to_le_bytes())?;
        w.write_all(&self.lanes.to_le_bytes())?;
        w.write_all(&self.salt)?;
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> Result<Self> {
        let mut buf = [0u8; CRYPTO_HEADER_LEN];
        r.read_exact(&mut buf).context("讀取加密標頭失敗")?;
        let kdf_id = buf[0];
        if kdf_id != KDF_ARGON2ID {
            bail!("不支援的 KDF 演算法識別碼：{kdf_id}");
        }
        let mem_kib = u32::from_le_bytes(buf[4..8].try_into().unwrap());
        let iters = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        let lanes = u32::from_le_bytes(buf[12..16].try_into().unwrap());
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&buf[16..32]);
        Ok(Self {
            kdf_id,
            mem_kib,
            iters,
            lanes,
            salt,
        })
    }
}

/// 持有經 Argon2id 衍生之 32B 金鑰（離開作用域自動 `zeroize` 清零）。
#[derive(Clone)]
pub struct CryptoContext {
    key: Zeroizing<[u8; 32]>,
}

impl CryptoContext {
    pub fn derive(password: &str, header: &CryptoHeader) -> Result<Self> {
        if password.is_empty() {
            bail!("密碼不得為空");
        }
        let params = Params::new(header.mem_kib, header.iters, header.lanes, Some(32))
            .map_err(|e| anyhow::anyhow!("Argon2id 參數無效：{e}"))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut key = Zeroizing::new([0u8; 32]);
        argon2
            .hash_password_into(password.as_bytes(), &header.salt, &mut *key)
            .map_err(|e| anyhow::anyhow!("Argon2id 金鑰衍生失敗：{e}"))?;
        Ok(Self { key })
    }

    pub fn encrypt(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|e| anyhow::anyhow!("產生隨機 nonce 失敗：{e}"))?;
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        let ct = cipher
            .encrypt(
                (&nonce_bytes).into(),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| anyhow::anyhow!("AEAD 加密失敗"))?;
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn decrypt(&self, blob: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        if blob.len() < NONCE_LEN + 16 {
            bail!("加密資料長度異常，可能已損壞或遭截斷");
        }
        let (nonce_slice, ct) = blob.split_at(NONCE_LEN);
        let nonce_arr: [u8; NONCE_LEN] = nonce_slice.try_into().unwrap();
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        cipher
            .decrypt(
                (&nonce_arr).into(),
                Payload { msg: ct, aad },
            )
            .map_err(|_| anyhow::anyhow!("密碼錯誤或封存資料已遭竄改"))
    }
}
