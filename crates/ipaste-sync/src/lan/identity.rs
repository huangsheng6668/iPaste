//! 设备身份：iroh SecretKey 的钥匙串持久化与 load-or-create。
//!
//! 与旧 Tauri 版读写同一条凭据（服务名 `iPaste`、账号 `device_sync_secret`），
//! 所以从旧版升级到原生版后本机身份不变，已配对设备仍然认得本机。

use std::sync::Arc;

use ipaste_core::credentials::CredentialStore;
use iroh::SecretKey;

/// 加载或生成设备身份私钥。钥匙串内容损坏时显式报错——静默重新生成会让所有
/// 已配对设备把本机当成陌生人。
pub fn load_or_create_device_secret(
    credentials: &Arc<dyn CredentialStore>,
) -> Result<SecretKey, String> {
    match credentials
        .read_device_identity()
        .map_err(|e| format!("读取设备身份失败：{e}"))?
    {
        Some(hex) => decode_hex_32(&hex).map(SecretKey::from),
        None => {
            // 竞态下若已有他方写入，凭据库会返回已有值而不是覆盖，这里以返回值为准。
            let candidate = encode_hex(&SecretKey::generate().to_bytes());
            let persisted = credentials
                .create_device_identity_if_absent(&candidate)
                .map_err(|e| format!("保存设备身份失败：{e}"))?;
            decode_hex_32(&persisted).map(SecretKey::from)
        }
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 钥匙串里存的是 64 位十六进制（32 字节 Ed25519 种子），与旧 Tauri 版一致。
fn decode_hex_32(input: &str) -> Result<[u8; 32], String> {
    let trimmed = input.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("设备私钥存储格式损坏".to_string());
    }
    let mut out = [0u8; 32];
    for (i, pair) in trimmed.as_bytes().chunks(2).enumerate() {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or("设备私钥存储格式损坏")?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or("设备私钥存储格式损坏")?;
        out[i] = (hi * 16 + lo) as u8;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipaste_core::credentials::{CredentialSlot, InMemoryCredentialStore};

    fn shared() -> (Arc<dyn CredentialStore>, Arc<InMemoryCredentialStore>) {
        let store = Arc::new(InMemoryCredentialStore::new());
        let creds: Arc<dyn CredentialStore> = store.clone();
        (creds, store)
    }

    #[test]
    fn load_or_create_is_stable_across_calls() {
        let (creds, _store) = shared();
        let a = load_or_create_device_secret(&creds).unwrap();
        let b = load_or_create_device_secret(&creds).unwrap();
        assert_eq!(a.to_bytes(), b.to_bytes(), "第二次加载必须得到同一把私钥");
    }

    #[test]
    fn corrupted_secret_fails_loudly() {
        let (creds, store) = shared();
        // 绕过凭据层的格式校验直接塞入坏值，模拟钥匙串内容损坏。
        store.insert_raw_for_test(&CredentialSlot::DeviceIdentitySecret, "zzzz");
        assert!(
            load_or_create_device_secret(&creds).is_err(),
            "损坏的私钥必须报错而非静默换新"
        );
    }

    #[test]
    fn existing_legacy_secret_is_reused_verbatim() {
        let (creds, store) = shared();
        let key = SecretKey::generate();
        store
            .create_device_identity_if_absent(&encode_hex(&key.to_bytes()))
            .expect("seed legacy value");
        assert_eq!(
            load_or_create_device_secret(&creds).unwrap().to_bytes(),
            key.to_bytes()
        );
    }

    #[test]
    fn stored_value_is_64_hex_like_the_legacy_build() {
        let (creds, store) = shared();
        let key = load_or_create_device_secret(&creds).unwrap();
        let stored = store.read_device_identity().unwrap().unwrap();
        assert_eq!(stored, encode_hex(&key.to_bytes()));
        assert_eq!(stored.len(), 64);
    }
}
