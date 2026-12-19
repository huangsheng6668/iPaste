//! Phase 5 安全测试：minisign 验签、trusted comment 版本绑定、防降级、HTTPS 强制与通道隔离。

use ipaste_updater::manifest::{evaluate_manifest, ManifestError, UpdateChannel};
use ipaste_updater::verify::{extract_signed_version, verify_signed_bytes, VerifyError};

#[test]
fn rejects_downgrade_and_equal_version_and_http_in_production() {
    let downgrade = r#"{
        "version": "1.11.0",
        "platforms": {
            "windows-x86_64": {"url": "https://example.com/a.msi", "signature": "sig"}
        }
    }"#;
    assert!(matches!(
        evaluate_manifest(downgrade, "1.12.1", "windows-x86_64", false),
        Err(ManifestError::DowngradeRejected { .. })
    ));

    let equal = r#"{
        "version": "1.12.1",
        "platforms": {
            "windows-x86_64": {"url": "https://example.com/a.msi", "signature": "sig"}
        }
    }"#;
    assert_eq!(
        evaluate_manifest(equal, "1.12.1", "windows-x86_64", false).unwrap(),
        None
    );

    let insecure = r#"{
        "version": "1.13.0",
        "platforms": {
            "windows-x86_64": {"url": "http://example.com/a.msi", "signature": "sig"}
        }
    }"#;
    assert!(matches!(
        evaluate_manifest(insecure, "1.12.1", "windows-x86_64", false),
        Err(ManifestError::InsecureUrl(_))
    ));
}

#[test]
fn minisign_verifier_rejects_bad_keys_tampered_sigs_and_missing_version_comment() {
    let pubkey = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    let err = verify_signed_bytes("bad-key", "1.13.0", b"payload", "bad-sig").unwrap_err();
    assert!(matches!(err, VerifyError::InvalidPublicKey(_)));

    let tampered_sig = "\
untrusted comment: signature from minisign secret key
RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3+sR4+l1Q2w+6m9s7z7z7z7z7z7z7z7z7z7z7z7z7z7z7
trusted comment: timestamp:1555779966\tfile:test\tversion:1.13.0
AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    let err = verify_signed_bytes(pubkey, "1.13.0", b"test", tampered_sig).unwrap_err();
    assert!(matches!(
        err,
        VerifyError::InvalidSignature(_) | VerifyError::SignatureMismatch(_)
    ));

    assert_eq!(
        extract_signed_version("timestamp:1710000000\tfile:iPaste.msi\tversion:1.13.0"),
        Some("1.13.0")
    );
    assert_eq!(
        extract_signed_version("timestamp:1710000000\tfile:iPaste.msi"),
        None
    );
}

#[test]
fn legacy_tauri_and_native_gpui_channels_are_distinct() {
    assert!(!UpdateChannel::LegacyTauriChannel.is_native_gpui());
    assert!(UpdateChannel::NativeGpuiPreview.is_native_gpui());
    assert!(UpdateChannel::NativeGpuiChannel.is_native_gpui());
    assert_ne!(
        UpdateChannel::LegacyTauriChannel.as_str(),
        UpdateChannel::NativeGpuiChannel.as_str()
    );
}
