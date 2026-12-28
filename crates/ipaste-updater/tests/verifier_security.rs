//! Phase 5 Task 1 安全测试：真实离线 minisign 密码学验签、三目标与产品绑定、防降级、摘要校验、重定向拦截与清单体积上限。
//!
//! 所有签名密钥均为测试内固定种子的离线测试密钥，绝不接触任何生产私钥或线上更新源。

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
#[path = "../../test-support/http_mock.rs"]
mod http_mock;
use http_mock::HttpMock;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use ipaste_updater::download::{download_to_staging, DownloadConfig, DownloadError};
use ipaste_updater::manifest::{
    evaluate_manifest, ManifestError, ReleaseAsset, ReleaseManifest, SigningStatus, Target,
    UpdateChannel, MAX_MANIFEST_BYTES,
};
use ipaste_updater::verify::{
    decode_public_key, extract_signed_version, verify_artifact, verify_signed_bytes, VerifyError,
};
use semver::Version;
use sha2::{Digest, Sha256};

const PRODUCT: &str = "iPaste";
const CURRENT_VERSION: &str = "1.12.1";
const NEXT_VERSION: &str = "1.13.0";

/// 仅测试夹具使用的最小 RFC 7693 BLAKE2b-512（用于生成 prehashed minisign 签名）。
/// 被测生产代码全部委托给 `minisign-verify`。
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
    h[0] ^= 0x0101_0040;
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

    fn tauri_pubkey_base64(&self) -> String {
        let mut raw = Vec::with_capacity(42);
        raw.extend_from_slice(&[0x45, 0x64]);
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(self.signing_key.verifying_key().as_bytes());
        let pub_text = format!(
            "untrusted comment: minisign public key: TESTKEY\n{}\n",
            BASE64.encode(raw)
        );
        BASE64.encode(pub_text.as_bytes())
    }

    fn sign_artifact(&self, data: &[u8], trusted_comment: &str, prehashed: bool) -> String {
        let sig_bytes = if prehashed {
            let digest = blake2b_512(data);
            self.signing_key.sign(&digest).to_bytes()
        } else {
            self.signing_key.sign(data).to_bytes()
        };
        let mut sig_line = Vec::with_capacity(74);
        sig_line.extend_from_slice(if prehashed { b"ED" } else { b"Ed" });
        sig_line.extend_from_slice(&self.key_id);
        sig_line.extend_from_slice(&sig_bytes);

        let mut global_msg = Vec::with_capacity(64 + trusted_comment.len());
        global_msg.extend_from_slice(&sig_bytes);
        global_msg.extend_from_slice(trusted_comment.as_bytes());
        let global_sig = self.signing_key.sign(&global_msg).to_bytes();

        let text = format!(
            "untrusted comment: signature from test key\n{}\ntrusted comment: {}\n{}\n",
            BASE64.encode(sig_line),
            trusted_comment,
            BASE64.encode(global_sig)
        );
        BASE64.encode(text.as_bytes())
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn build_manifest(
    product: &str,
    version: &str,
    target: Target,
    payload: &[u8],
    signature: String,
) -> ReleaseManifest {
    let mut targets = BTreeMap::new();
    targets.insert(
        target,
        ReleaseAsset {
            url: format!(
                "https://releases.ipaste.example/native/v{version}/iPaste-{}.bin",
                target.triple()
            ),
            size: payload.len() as u64,
            sha256: sha256_hex(payload),
            signature,
            min_os: target.min_os_floor().to_string(),
            signing_status: SigningStatus::LocalTestSigned,
        },
    );
    ReleaseManifest {
        product: product.to_string(),
        channel: UpdateChannel::NativeGpuiPreview,
        version: version.to_string(),
        notes: Some("Synthetic release".into()),
        pub_date: Some("2026-12-20T00:00:00Z".into()),
        targets,
    }
}

#[test]
fn accepts_valid_target_signature() {
    let kp = TestMinisignKeypair::from_seed([0x11; 32], *b"TESTKEY1");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"synthetic-ipaste-gpui-windows-x64-binary";
    let comment = format!(
        "timestamp:1766188800\tproduct:{PRODUCT}\ttarget:{}\tversion:{NEXT_VERSION}",
        Target::WindowsX86_64.triple()
    );
    let sig = kp.sign_artifact(payload, &comment, true);
    let manifest = build_manifest(PRODUCT, NEXT_VERSION, Target::WindowsX86_64, payload, sig);
    let raw = serde_json::to_vec(&manifest).unwrap();
    let parsed = ReleaseManifest::parse_with_policy(&raw, &["releases.ipaste.example"], false)
        .expect("合法 HTTPS 白名单清单应解析通过");

    let tmp = tempfile::tempdir().unwrap();
    let artifact_path = tmp.path().join("iPaste.bin");
    fs::write(&artifact_path, payload).unwrap();
    let cancel = AtomicBool::new(false);

    let verified = verify_artifact(
        &artifact_path,
        None,
        &parsed,
        Target::WindowsX86_64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &cancel,
    )
    .expect("合法签名与三目标绑定必须验签通过");

    assert_eq!(verified.version(), NEXT_VERSION);
    assert_eq!(verified.product(), PRODUCT);
    assert_eq!(verified.target(), Some(Target::WindowsX86_64));
    assert_eq!(verified.sha256_hex(), sha256_hex(payload));
}

#[test]
fn rejects_wrong_product() {
    let kp = TestMinisignKeypair::from_seed([0x12; 32], *b"TESTKEY2");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"other-product-payload";
    let comment = format!(
        "timestamp:1766188800\tproduct:EvilApp\ttarget:{}\tversion:{NEXT_VERSION}",
        Target::MacosAarch64.triple()
    );
    let sig = kp.sign_artifact(payload, &comment, true);
    let manifest = build_manifest("EvilApp", NEXT_VERSION, Target::MacosAarch64, payload, sig);
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.bin");
    fs::write(&p, payload).unwrap();

    let err = verify_artifact(
        &p,
        None,
        &manifest,
        Target::MacosAarch64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, VerifyError::ProductMismatch { .. }));
}

#[test]
fn rejects_wrong_version() {
    let kp = TestMinisignKeypair::from_seed([0x13; 32], *b"TESTKEY3");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"version-mismatch-payload";
    let comment = format!(
        "timestamp:1766188800\tproduct:{PRODUCT}\ttarget:{}\tversion:1.14.0",
        Target::MacosX86_64.triple()
    );
    let sig = kp.sign_artifact(payload, &comment, true);
    let manifest = build_manifest(PRODUCT, NEXT_VERSION, Target::MacosX86_64, payload, sig);
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.bin");
    fs::write(&p, payload).unwrap();

    let err = verify_artifact(
        &p,
        None,
        &manifest,
        Target::MacosX86_64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, VerifyError::VersionMismatch { .. }));
}

#[test]
fn rejects_target_mismatch() {
    let kp = TestMinisignKeypair::from_seed([0x14; 32], *b"TESTKEY4");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"intel-binary-replayed-for-arm64";
    // 签名绑定到 x86_64-apple-darwin，但被塞入 aarch64-apple-darwin 清单条目
    let comment = format!(
        "timestamp:1766188800\tproduct:{PRODUCT}\ttarget:{}\tversion:{NEXT_VERSION}",
        Target::MacosX86_64.triple()
    );
    let sig = kp.sign_artifact(payload, &comment, true);
    let manifest = build_manifest(PRODUCT, NEXT_VERSION, Target::MacosAarch64, payload, sig);
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.bin");
    fs::write(&p, payload).unwrap();

    let err = verify_artifact(
        &p,
        None,
        &manifest,
        Target::MacosAarch64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, VerifyError::TargetCommentMismatch { .. }));

    // 请求清单里不存在的目标也应直接失败
    let err_missing = verify_artifact(
        &p,
        None,
        &manifest,
        Target::WindowsX86_64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err_missing, VerifyError::TargetMismatch(_)));
}

#[test]
fn rejects_downgrade() {
    let kp = TestMinisignKeypair::from_seed([0x15; 32], *b"TESTKEY5");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"old-version-payload";
    let comment = format!(
        "timestamp:1766188800\tproduct:{PRODUCT}\ttarget:{}\tversion:1.11.0",
        Target::WindowsX86_64.triple()
    );
    let sig = kp.sign_artifact(payload, &comment, true);
    let manifest = build_manifest(PRODUCT, "1.11.0", Target::WindowsX86_64, payload, sig);
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.bin");
    fs::write(&p, payload).unwrap();

    let err = verify_artifact(
        &p,
        None,
        &manifest,
        Target::WindowsX86_64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, VerifyError::DowngradeRejected { .. }));
}

#[test]
fn rejects_unsigned_package() {
    let kp = TestMinisignKeypair::from_seed([0x16; 32], *b"TESTKEY6");
    let pubkey = kp.tauri_pubkey_base64();
    let payload = b"unsigned-payload";
    let manifest = build_manifest(
        PRODUCT,
        NEXT_VERSION,
        Target::WindowsX86_64,
        payload,
        String::new(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.bin");
    fs::write(&p, payload).unwrap();

    let err = verify_artifact(
        &p,
        Some(""),
        &manifest,
        Target::WindowsX86_64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(err, VerifyError::UnsignedArtifact);
}

#[test]
fn rejects_tampered_digest() {
    let kp = TestMinisignKeypair::from_seed([0x17; 32], *b"TESTKEY7");
    let pubkey = kp.tauri_pubkey_base64();
    let original = b"genuine-payload-bytes";
    let tampered = b"tamperd-payload-bytes";
    assert_eq!(original.len(), tampered.len());
    let comment = format!(
        "timestamp:1766188800\tproduct:{PRODUCT}\ttarget:{}\tversion:{NEXT_VERSION}",
        Target::WindowsX86_64.triple()
    );
    let sig = kp.sign_artifact(original, &comment, true);
    let manifest = build_manifest(PRODUCT, NEXT_VERSION, Target::WindowsX86_64, original, sig);
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.bin");
    fs::write(&p, tampered).unwrap();

    let err = verify_artifact(
        &p,
        None,
        &manifest,
        Target::WindowsX86_64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &pubkey,
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(err, VerifyError::DigestMismatch);
}

#[test]
fn rejects_bad_signature() {
    let signer = TestMinisignKeypair::from_seed([0x18; 32], *b"TESTKEY8");
    let wrong_verifier = TestMinisignKeypair::from_seed([0x99; 32], *b"TESTKEY9");
    let payload = b"signed-by-wrong-key";
    let comment = format!(
        "timestamp:1766188800\tproduct:{PRODUCT}\ttarget:{}\tversion:{NEXT_VERSION}",
        Target::WindowsX86_64.triple()
    );
    let sig = signer.sign_artifact(payload, &comment, true);
    let manifest = build_manifest(PRODUCT, NEXT_VERSION, Target::WindowsX86_64, payload, sig);
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.bin");
    fs::write(&p, payload).unwrap();

    let err = verify_artifact(
        &p,
        None,
        &manifest,
        Target::WindowsX86_64,
        &Version::parse(CURRENT_VERSION).unwrap(),
        &wrong_verifier.tauri_pubkey_base64(),
        PRODUCT,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, VerifyError::SignatureMismatch(_)));
}

#[test]
fn rejects_untrusted_redirect() {
    let server = HttpMock::new(302, "Location: https://evil.untrusted/drop.exe\r\n", "");
    let tmp = tempfile::tempdir().unwrap();
    let cfg = DownloadConfig {
        max_bytes: 1024,
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(5),
        allow_http_loopback: true,
        allowed_hosts: vec!["127.0.0.1".into()],
    };
    let err = download_to_staging(
        &format!("{}/pkg.bin", server.url),
        tmp.path(),
        "pkg.bin",
        &cfg,
        &AtomicBool::new(false),
        |_, _| {},
    )
    .unwrap_err();
    assert_eq!(err, DownloadError::RedirectRejected(302));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn rejects_oversized_manifest() {
    let oversized = vec![b' '; MAX_MANIFEST_BYTES + 1];
    let err = ReleaseManifest::parse(&oversized).unwrap_err();
    assert!(matches!(err, ManifestError::OversizedManifest { .. }));
}

#[test]
fn legacy_tauri_signed_version_policy_and_repo_pubkey_remain_compatible() {
    // 1. 只读验证仓库公开的 Tauri updater 公钥编码能被 minisign-verify 正常解码
    const REPO_PUBLIC_KEY_B64: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IERENTFGRUE2NUEyRjAxMDQKUldRRUFTOWFwdjVSM1NGTTZOaUl2UlJFQVZBUEx1a3ZGY0JGcThINzc4TnF5RHdvcVh1R256NWQK";
    let pk = decode_public_key(REPO_PUBLIC_KEY_B64).expect("现有 Tauri updater 公钥应能正常解码");
    assert!(pk
        .untrusted_comment()
        .is_some_and(|c| c.contains("minisign public key")));

    // 2. 验证 legacy non-prehashed 签名 + version: trusted comment 正常通过
    let kp = TestMinisignKeypair::from_seed([0x21; 32], *b"LEGACYT1");
    let payload = b"legacy-tauri-update-payload";
    let comment = "timestamp:1766188800\tfile:iPaste_1.13.0_x64-setup.exe\tversion:1.13.0";
    let sig = kp.sign_artifact(payload, comment, false);
    let verified_ver = verify_signed_bytes(&kp.tauri_pubkey_base64(), "1.13.0", payload, &sig)
        .expect("legacy Tauri version: 签名策略必须继续通过");
    assert_eq!(verified_ver, "1.13.0");

    // 3. 缺 version: 的老 CLI 签名必须拒绝
    let no_ver_sig = kp.sign_artifact(payload, "timestamp:1766188800\tfile:old.exe", false);
    let err =
        verify_signed_bytes(&kp.tauri_pubkey_base64(), "1.13.0", payload, &no_ver_sig).unwrap_err();
    assert_eq!(err, VerifyError::MissingSignedVersion);

    // 4. legacy manifest 拒绝降级、同版本返回 None、拒绝生产 HTTP
    let downgrade = r#"{"version":"1.11.0","platforms":{"windows-x86_64":{"url":"https://example.com/a.exe","signature":"s"}}}"#;
    assert!(matches!(
        evaluate_manifest(downgrade, CURRENT_VERSION, "windows-x86_64", false),
        Err(ManifestError::DowngradeRejected { .. })
    ));
    let equal = r#"{"version":"1.12.1","platforms":{"windows-x86_64":{"url":"https://example.com/a.exe","signature":"s"}}}"#;
    assert_eq!(
        evaluate_manifest(equal, CURRENT_VERSION, "windows-x86_64", false).unwrap(),
        None
    );
    let insecure = r#"{"version":"1.13.0","platforms":{"windows-x86_64":{"url":"http://example.com/a.exe","signature":"s"}}}"#;
    assert!(matches!(
        evaluate_manifest(insecure, CURRENT_VERSION, "windows-x86_64", false),
        Err(ManifestError::InsecureUrl(_))
    ));
    assert_eq!(
        extract_signed_version("timestamp:1710000000\tfile:iPaste.msi\tversion:1.13.0"),
        Some("1.13.0")
    );
}

#[test]
fn stable_channel_accepts_historical_ids_and_keeps_update_paths() {
    for id in ["stable", "legacy-tauri", "legacy-tauri-channel"] {
        let channel: UpdateChannel = serde_json::from_value(serde_json::json!(id)).unwrap();
        assert_eq!(channel, UpdateChannel::Stable);
        assert_eq!(channel.as_str(), "stable");
        assert_eq!(channel.manifest_rel_path(), "latest.json");
        assert_eq!(channel.release_tag_prefix(), "iPaste-v");
    }
}

#[test]
fn stable_and_target_manifests_are_distinct() {
    assert!(!UpdateChannel::Stable.uses_target_manifest());
    assert!(UpdateChannel::NativeGpuiPreview.uses_target_manifest());
    assert!(UpdateChannel::NativeGpuiChannel.uses_target_manifest());
    assert_ne!(
        UpdateChannel::Stable.manifest_rel_path(),
        UpdateChannel::NativeGpuiPreview.manifest_rel_path()
    );
    assert_ne!(
        UpdateChannel::Stable.manifest_rel_path(),
        UpdateChannel::NativeGpuiChannel.manifest_rel_path()
    );
    assert_ne!(
        UpdateChannel::NativeGpuiPreview.manifest_rel_path(),
        UpdateChannel::NativeGpuiChannel.manifest_rel_path()
    );
}

#[test]
fn native_gpui_1_0_0_accepts_1_0_1_and_rejects_downgrade() {
    let upgrade = r#"{"version":"1.0.1","platforms":{"windows-x86_64":{"url":"https://example.com/iPaste-gpui_1.0.1.exe","signature":"s"}}}"#;
    let parsed = evaluate_manifest(upgrade, "1.0.0", "windows-x86_64", false)
        .expect("1.0.0 -> 1.0.1 应放行")
        .expect("存在更高版本");
    assert_eq!(parsed.version, "1.0.1");

    let equal = r#"{"version":"1.0.0","platforms":{"windows-x86_64":{"url":"https://example.com/iPaste-gpui_1.0.0.exe","signature":"s"}}}"#;
    assert_eq!(
        evaluate_manifest(equal, "1.0.0", "windows-x86_64", false).unwrap(),
        None
    );

    let downgrade = r#"{"version":"0.9.9","platforms":{"windows-x86_64":{"url":"https://example.com/iPaste-gpui_0.9.9.exe","signature":"s"}}}"#;
    assert!(matches!(
        evaluate_manifest(downgrade, "1.0.0", "windows-x86_64", false),
        Err(ManifestError::DowngradeRejected { .. })
    ));
}
