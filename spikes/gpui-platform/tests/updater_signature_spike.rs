//! Task 0.4 / Foundation Task 2 Step 7 离线更新验签 spike 测试。
//!
//! 所有签名密钥均为本测试内即时构造的固定种子临时测试密钥，不读取、不接触任何
//! 生产私钥或线上更新源。仅以只读方式验证仓库内公开的 `tauri.conf.json` 公钥格式
//! 能被 `minisign-verify` 正常解码。

use std::collections::BTreeMap;
use std::io::{self, Cursor, Read};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use gpui_platform_spike::updater::{
    decode_public_key, verify_artifact_bytes, verify_artifact_reader, NativeTargetArtifact,
    NativeUpdateManifest, UpdaterVerifyError, VerifyPolicy,
};
use sha2::{Digest, Sha256};

const PRODUCT: &str = "iPaste";
const TARGET: &str = "windows-x86_64";
const CURRENT_VERSION: &str = "1.12.1";
const NEXT_VERSION: &str = "1.13.0";

/// 仅测试夹具使用的最小 RFC 7693 BLAKE2b-512（用于生成 prehashed minisign 签名）。
/// 被测生产验签代码完全委托给 `minisign-verify`，不手写任何密码学验证逻辑。
fn blake2b_512(input: &[u8]) -> [u8; 64] {
    const IV: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    const SIGMA: [[usize; 16]; 10] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
        [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
        [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
        [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
        [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
        [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
        [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
        [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
        [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    ];

    fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    }

    fn compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
        let mut m = [0u64; 16];
        for i in 0..16 {
            m[i] = u64::from_le_bytes(block[i * 8..(i + 1) * 8].try_into().unwrap());
        }
        let mut v = [0u64; 16];
        v[0..8].copy_from_slice(h);
        v[8..16].copy_from_slice(&IV);
        v[12] ^= t as u64;
        v[13] ^= (t >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for round in 0..12 {
            let s = &SIGMA[round % 10];
            g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
            g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
            g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
            g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
            g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
            g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
            g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
            g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
        }
        for i in 0..8 {
            h[i] ^= v[i] ^ v[i + 8];
        }
    }

    let mut h = IV;
    h[0] ^= 0x0101_0040; // fanout=1, depth=1, digest_len=64, key_len=0

    let mut offset = 0usize;
    let mut t: u128 = 0;
    while input.len().saturating_sub(offset) > 128 {
        let block: &[u8; 128] = input[offset..offset + 128].try_into().unwrap();
        offset += 128;
        t += 128;
        compress(&mut h, block, t, false);
    }

    let mut last_block = [0u8; 128];
    let rem = &input[offset..];
    last_block[..rem.len()].copy_from_slice(rem);
    t += rem.len() as u128;
    compress(&mut h, &last_block, t, true);

    let mut out = [0u8; 64];
    for (i, word) in h.iter().enumerate() {
        out[i * 8..(i + 1) * 8].copy_from_slice(&word.to_le_bytes());
    }
    out
}

struct TestMinisignKeypair {
    signing_key: SigningKey,
    key_id: [u8; 8],
}

impl TestMinisignKeypair {
    fn from_seed(seed: [u8; 32], key_id: [u8; 8]) -> Self {
        Self {
            signing_key: SigningKey::from_bytes(&seed),
            key_id,
        }
    }

    /// 按 Tauri updater 兼容格式输出外层 base64 包装的 minisign 公钥文本。
    fn tauri_pubkey_base64(&self) -> String {
        let mut raw = Vec::with_capacity(42);
        raw.extend_from_slice(&[0x45, 0x64]); // "Ed"
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(self.signing_key.verifying_key().as_bytes());
        let pub_text = format!(
            "untrusted comment: minisign public key: TESTKEY\n{}\n",
            BASE64.encode(raw)
        );
        BASE64.encode(pub_text.as_bytes())
    }

    /// 签发 minisign 签名并按 Tauri 格式做外层 base64 编码。
    fn sign_artifact(&self, data: &[u8], trusted_comment: &str, prehashed: bool) -> String {
        let sig_bytes = if prehashed {
            let digest = blake2b_512(data);
            self.signing_key.sign(&digest).to_bytes()
        } else {
            self.signing_key.sign(data).to_bytes()
        };

        let mut bin1 = Vec::with_capacity(74);
        if prehashed {
            bin1.extend_from_slice(&[0x45, 0x44]); // "ED" prehashed
        } else {
            bin1.extend_from_slice(&[0x45, 0x64]); // "Ed" legacy
        }
        bin1.extend_from_slice(&self.key_id);
        bin1.extend_from_slice(&sig_bytes);

        let mut global_msg = Vec::with_capacity(64 + trusted_comment.len());
        global_msg.extend_from_slice(&sig_bytes);
        global_msg.extend_from_slice(trusted_comment.as_bytes());
        let global_sig = self.signing_key.sign(&global_msg).to_bytes();

        let sig_text = format!(
            "untrusted comment: signature from test key\n{}\ntrusted comment: {}\n{}\n",
            BASE64.encode(bin1),
            trusted_comment,
            BASE64.encode(global_sig),
        );
        BASE64.encode(sig_text.as_bytes())
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn build_manifest_json(
    product: &str,
    version: &str,
    target_key: &str,
    size: u64,
    sha256: String,
    signature: String,
) -> String {
    let mut targets = BTreeMap::new();
    targets.insert(
        target_key.to_string(),
        NativeTargetArtifact {
            url: format!("https://updates.example.invalid/{version}/{target_key}.bin"),
            size,
            sha256,
            signature,
        },
    );
    let manifest = NativeUpdateManifest {
        product: product.to_string(),
        version: version.to_string(),
        targets,
    };
    serde_json::to_string(&manifest).unwrap()
}

fn default_policy<'a>(pubkey_base64: &'a str) -> VerifyPolicy<'a> {
    VerifyPolicy {
        pubkey_base64,
        expected_product: PRODUCT,
        current_version: CURRENT_VERSION,
        expected_target: TARGET,
        require_prehashed: true,
    }
}

#[test]
fn valid_prehashed_signature_and_manifest_returns_verified_artifact() {
    let kp = TestMinisignKeypair::from_seed([0x11; 32], *b"TESTKEY1");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"synthetic-ipaste-gpui-installer-payload-v1.13.0";
    let comment = format!(
        "timestamp:1766188800\tfile:iPaste-setup.exe\tversion:{NEXT_VERSION}\ttarget:{TARGET}\tproduct:{PRODUCT}"
    );
    let sig = kp.sign_artifact(payload, &comment, true);
    let digest = sha256_hex(payload);
    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        digest.clone(),
        sig,
    );

    let verified = verify_artifact_bytes(&default_policy(&pubkey), &manifest, payload)
        .expect("合法签名与清单必须验证通过");

    assert_eq!(verified.product(), PRODUCT);
    assert_eq!(verified.version(), NEXT_VERSION);
    assert_eq!(verified.target(), TARGET);
    assert_eq!(verified.signed_version(), NEXT_VERSION);
    assert_eq!(verified.sha256_hex(), digest);
    assert_eq!(verified.size(), payload.len() as u64);
}

#[test]
fn rejects_tampered_artifact_bytes() {
    let kp = TestMinisignKeypair::from_seed([0x12; 32], *b"TESTKEY2");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"authentic-release-binary-bytes";
    let mut tampered = payload.to_vec();
    tampered[0] ^= 0x01;

    let comment = format!("timestamp:1766188800\tfile:app.bin\tversion:{NEXT_VERSION}");
    let sig = kp.sign_artifact(payload, &comment, true);

    // 情况 A：清单摘要仍是原包摘要 → 摘要阶段即拦截
    let manifest_orig_hash = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig.clone(),
    );
    let err = verify_artifact_bytes(&default_policy(&pubkey), &manifest_orig_hash, &tampered)
        .unwrap_err();
    assert_eq!(err, UpdaterVerifyError::DigestMismatch);

    // 情况 B：攻击者同时篡改未签清单里的 sha256 → 仍被 minisign 验签拦截
    let manifest_forged_hash = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        tampered.len() as u64,
        sha256_hex(&tampered),
        sig,
    );
    let err = verify_artifact_bytes(&default_policy(&pubkey), &manifest_forged_hash, &tampered)
        .unwrap_err();
    assert_eq!(err, UpdaterVerifyError::SignatureVerificationFailed);
}

#[test]
fn rejects_truncated_partial_download() {
    let kp = TestMinisignKeypair::from_seed([0x13; 32], *b"TESTKEY3");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"full-artifact-payload-bytes-0123456789";
    let comment = format!("timestamp:1766188800\tversion:{NEXT_VERSION}");
    let sig = kp.sign_artifact(payload, &comment, true);
    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig,
    );

    let err =
        verify_artifact_bytes(&default_policy(&pubkey), &manifest, &payload[..12]).unwrap_err();
    assert_eq!(err, UpdaterVerifyError::SizeMismatch);
}

#[test]
fn rejects_wrong_signing_key() {
    let trusted_kp = TestMinisignKeypair::from_seed([0x14; 32], *b"TRUSTEDK");
    let rogue_kp = TestMinisignKeypair::from_seed([0x99; 32], *b"ROGUEKEY");
    let payload = b"rogue-signed-binary";
    let comment = format!("timestamp:1766188800\tversion:{NEXT_VERSION}");
    let sig = rogue_kp.sign_artifact(payload, &comment, true);
    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig,
    );

    let err = verify_artifact_bytes(
        &default_policy(&trusted_kp.tauri_pubkey_base64()),
        &manifest,
        payload,
    )
    .unwrap_err();
    assert_eq!(err, UpdaterVerifyError::SignatureVerificationFailed);
}

#[test]
fn rejects_tampered_trusted_comment_version() {
    let kp = TestMinisignKeypair::from_seed([0x15; 32], *b"TESTKEY5");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"payload-for-comment-tamper";
    let comment = "timestamp:1766188800\tversion:1.12.9";
    let sig_b64 = kp.sign_artifact(payload, comment, true);

    // 解开外层 base64，篡改 trusted comment 里的 version 但不重签 global signature
    let decoded = String::from_utf8(BASE64.decode(sig_b64).unwrap()).unwrap();
    let forged = decoded.replace("version:1.12.9", "version:1.13.0");
    let forged_b64 = BASE64.encode(forged.as_bytes());

    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        forged_b64,
    );

    let err = verify_artifact_bytes(&default_policy(&pubkey), &manifest, payload).unwrap_err();
    assert_eq!(err, UpdaterVerifyError::SignatureVerificationFailed);
}

#[test]
fn rejects_missing_signed_version_in_trusted_comment() {
    let kp = TestMinisignKeypair::from_seed([0x16; 32], *b"TESTKEY6");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"payload-without-signed-version";
    let sig = kp.sign_artifact(payload, "timestamp:1766188800\tfile:app.bin", true);
    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig,
    );

    let err = verify_artifact_bytes(&default_policy(&pubkey), &manifest, payload).unwrap_err();
    assert_eq!(err, UpdaterVerifyError::MissingSignedVersion);
}

#[test]
fn rejects_signed_version_mismatch_against_manifest() {
    let kp = TestMinisignKeypair::from_seed([0x17; 32], *b"TESTKEY7");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"payload-replayed-from-1.12.5";
    let sig = kp.sign_artifact(payload, "timestamp:1766188800\tversion:1.12.5", true);
    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig,
    );

    let err = verify_artifact_bytes(&default_policy(&pubkey), &manifest, payload).unwrap_err();
    assert_eq!(err, UpdaterVerifyError::SignedVersionMismatch);
}

#[test]
fn rejects_downgrade_and_same_version() {
    let kp = TestMinisignKeypair::from_seed([0x18; 32], *b"TESTKEY8");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"older-or-same-version-payload";

    for candidate in ["1.12.0", "1.12.1", "v1.12.1"] {
        let comment = format!("timestamp:1766188800\tversion:{candidate}");
        let sig = kp.sign_artifact(payload, &comment, true);
        let manifest = build_manifest_json(
            PRODUCT,
            candidate,
            TARGET,
            payload.len() as u64,
            sha256_hex(payload),
            sig,
        );
        let err = verify_artifact_bytes(&default_policy(&pubkey), &manifest, payload).unwrap_err();
        assert_eq!(
            err,
            UpdaterVerifyError::DowngradeOrSameVersion,
            "候选版本 {candidate} 不得通过防降级检查"
        );
    }
}

#[test]
fn rejects_target_mismatch_and_missing_target() {
    let kp = TestMinisignKeypair::from_seed([0x19; 32], *b"TESTKEY9");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"mac-arm64-binary";

    // 清单缺 windows-x86_64 条目
    let sig_missing = kp.sign_artifact(
        payload,
        &format!("timestamp:1766188800\tversion:{NEXT_VERSION}\ttarget:darwin-aarch64"),
        true,
    );
    let manifest_missing = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        "darwin-aarch64",
        payload.len() as u64,
        sha256_hex(payload),
        sig_missing.clone(),
    );
    let err =
        verify_artifact_bytes(&default_policy(&pubkey), &manifest_missing, payload).unwrap_err();
    assert_eq!(err, UpdaterVerifyError::TargetMissing);

    // 清单把 darwin-aarch64 包挂到 windows-x86_64 键下，但受签 trusted comment 绑定了 darwin-aarch64
    let manifest_swapped = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig_missing,
    );
    let err =
        verify_artifact_bytes(&default_policy(&pubkey), &manifest_swapped, payload).unwrap_err();
    assert_eq!(err, UpdaterVerifyError::TargetCommentMismatch);
}

#[test]
fn rejects_product_mismatch() {
    let kp = TestMinisignKeypair::from_seed([0x1a; 32], *b"TESTKEYA");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"other-product-payload";
    let sig = kp.sign_artifact(
        payload,
        &format!("timestamp:1766188800\tversion:{NEXT_VERSION}\tproduct:OtherApp"),
        true,
    );

    let manifest_wrong_product = build_manifest_json(
        "OtherApp",
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig.clone(),
    );
    assert_eq!(
        verify_artifact_bytes(&default_policy(&pubkey), &manifest_wrong_product, payload)
            .unwrap_err(),
        UpdaterVerifyError::ProductMismatch
    );

    let manifest_comment_mismatch = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        sig,
    );
    assert_eq!(
        verify_artifact_bytes(
            &default_policy(&pubkey),
            &manifest_comment_mismatch,
            payload
        )
        .unwrap_err(),
        UpdaterVerifyError::ProductCommentMismatch
    );
}

#[test]
fn rejects_legacy_unprehashed_signature_when_prehashed_required() {
    let kp = TestMinisignKeypair::from_seed([0x1b; 32], *b"TESTKEYB");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"legacy-mode-signature-payload";
    let comment = format!("timestamp:1766188800\tversion:{NEXT_VERSION}");
    let legacy_sig = kp.sign_artifact(payload, &comment, false);
    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(payload),
        legacy_sig,
    );

    // 严格模式（原生更新器默认）拒绝非 prehashed 签名
    assert_eq!(
        verify_artifact_bytes(&default_policy(&pubkey), &manifest, payload).unwrap_err(),
        UpdaterVerifyError::SignatureVerificationFailed
    );

    // 显式允许 legacy 模式时可验证通过（兼容旧签发工具路径）
    let mut compat_policy = default_policy(&pubkey);
    compat_policy.require_prehashed = false;
    let verified = verify_artifact_bytes(&compat_policy, &manifest, payload)
        .expect("显式放开 legacy 兼容时应验证通过");
    assert_eq!(verified.version(), NEXT_VERSION);
}

struct CancellingReader<'a> {
    inner: Cursor<&'a [u8]>,
    cancel_after_chunks: usize,
    chunks_read: usize,
    cancel_flag: &'a AtomicBool,
}

impl<'a> Read for CancellingReader<'a> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let cap = buf.len().min(16);
        let n = self.inner.read(&mut buf[..cap])?;
        self.chunks_read += 1;
        if self.chunks_read >= self.cancel_after_chunks {
            self.cancel_flag.store(true, Ordering::SeqCst);
        }
        Ok(n)
    }
}

#[test]
fn aborts_cleanly_on_cancellation_and_never_produces_verified_artifact() {
    let kp = TestMinisignKeypair::from_seed([0x1c; 32], *b"TESTKEYC");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = vec![0xABu8; 256];
    let comment = format!("timestamp:1766188800\tversion:{NEXT_VERSION}");
    let sig = kp.sign_artifact(&payload, &comment, true);
    let manifest = build_manifest_json(
        PRODUCT,
        NEXT_VERSION,
        TARGET,
        payload.len() as u64,
        sha256_hex(&payload),
        sig,
    );

    let cancel_flag = AtomicBool::new(false);
    let reader = CancellingReader {
        inner: Cursor::new(&payload),
        cancel_after_chunks: 2,
        chunks_read: 0,
        cancel_flag: &cancel_flag,
    };

    let err = verify_artifact_reader(&default_policy(&pubkey), &manifest, reader, &cancel_flag)
        .unwrap_err();
    assert_eq!(err, UpdaterVerifyError::Cancelled);
}

#[test]
fn decodes_existing_tauri_updater_public_key_format_readonly() {
    // 仅只读验证仓库公开的 Tauri updater 公钥编码能被 minisign-verify 正常解析
    const REPO_PUBLIC_KEY_B64: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IERENTFGRUE2NUEyRjAxMDQKUldRRUFTOWFwdjVSM1NGTTZOaUl2UlJFQVZBUEx1a3ZGY0JGcThINzc4TnF5RHdvcVh1R256NWQK";
    let pk = decode_public_key(REPO_PUBLIC_KEY_B64)
        .expect("现有 Tauri updater 公钥格式必须能被 minisign-verify 正常解码");
    assert!(
        pk.untrusted_comment()
            .is_some_and(|c| c.contains("minisign public key")),
        "公钥注释应保留 minisign 公钥头"
    );
}
