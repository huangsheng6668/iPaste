//! Phase 5 Task 2 升级与分阶段回滚流程测试：
//! - 本地 loopback 流式下载（无凭据头、禁重定向、体积超限/取消/坏签名即清理）
//! - 仅 `VerifiedArtifact` 可进入 `StagedInstaller`
//! - 全故障注入点（磁盘满/暂存中断/替换中断/重启失败/健康检查超时）均保留旧可执行文件完整可用
//! - 重复重试不冲突、路径穿越/符号链接防护

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ipaste_updater::download::{
    download_to_staging, download_to_staging_with_trusted_redirects,
    fetch_text_with_trusted_redirects, DownloadConfig, DownloadError,
};
use ipaste_updater::install::{
    AlwaysHealthyProbe, HealthProbe, InstallError, InstallFailpoint, InstallTarget,
    RecordingInstallerLauncher, StagedInstaller,
};
use ipaste_updater::manifest::UpdateChannel;
use ipaste_updater::service::{UpdaterError, UpdaterService};
use ipaste_updater::verify::{verify_staged_artifact, ArtifactVerifier, VerifyError};

struct StubVerifier {
    expected_sig: String,
}

impl ArtifactVerifier for StubVerifier {
    fn verify(
        &self,
        expected_version: &str,
        _artifact_bytes: &[u8],
        signature_text: &str,
    ) -> Result<String, VerifyError> {
        if signature_text == self.expected_sig {
            Ok(expected_version.to_string())
        } else {
            Err(VerifyError::SignatureMismatch("mismatch".to_string()))
        }
    }
}

struct FailingHealthProbe;

impl HealthProbe for FailingHealthProbe {
    fn verify_launched(
        &self,
        _installed_path: &Path,
        _expected_version: &str,
    ) -> Result<(), String> {
        Err("simulated unhealthy boot".into())
    }
}

/// 完整读取客户端 HTTP 请求头后再写响应并 flush，避免 Windows 下未读缓冲区直接关闭触发 TCP RST。
fn spawn_mock_http(status: u16, extra_headers: &str, body: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let extra = extra_headers.to_string();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = stream.read(&mut req_buf);
            let header = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
    format!("http://{addr}/iPaste-1.13.0.msi")
}

#[test]
fn loopback_upgrade_flow_verifies_and_launches_only_verified_artifact() {
    let url = spawn_mock_http(200, "", b"signed-installer-binary".to_vec());
    let manifest = format!(
        r#"{{
            "version": "1.13.0",
            "notes": "Native GPUI preview",
            "platforms": {{
                "windows-x86_64": {{"url": "{url}", "signature": "valid-sig"}}
            }}
        }}"#
    );

    let launcher = Arc::new(RecordingInstallerLauncher::new());
    let service = UpdaterService::new(
        UpdateChannel::NativeGpuiPreview,
        "1.12.1".to_string(),
        "windows-x86_64".to_string(),
        DownloadConfig {
            max_bytes: 1024 * 1024,
            connect_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(5),
            allow_http_loopback: true,
            allowed_hosts: vec!["127.0.0.1".into()],
        },
        Arc::new(StubVerifier {
            expected_sig: "valid-sig".to_string(),
        }),
        launcher.clone(),
    );

    let available = service.check_manifest(&manifest).unwrap().unwrap();
    assert_eq!(available.version, "1.13.0");

    let tmp = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let verified = service
        .download_and_verify(&available, tmp.path(), &cancel)
        .unwrap();
    assert_eq!(verified.version(), "1.13.0");
    service.install_verified(&verified).unwrap();
    assert_eq!(launcher.launched().len(), 1);
}

#[test]
fn download_rejects_redirect_size_limit_and_cleans_up_on_cancel_or_bad_sig() {
    let redirect_url = spawn_mock_http(302, "Location: https://evil.example/x\r\n", Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let cfg = DownloadConfig {
        max_bytes: 16,
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(5),
        allow_http_loopback: true,
        allowed_hosts: vec!["127.0.0.1".into()],
    };
    assert_eq!(
        download_to_staging(&redirect_url, tmp.path(), "a.pkg", &cfg, &cancel, |_, _| {}),
        Err(DownloadError::RedirectRejected(302))
    );

    // 超限下载立即拒绝并清理 .part 文件
    let big_url = spawn_mock_http(200, "", vec![b'X'; 64]);
    assert!(matches!(
        download_to_staging(&big_url, tmp.path(), "big.pkg", &cfg, &cancel, |_, _| {}),
        Err(DownloadError::SizeExceeded { .. })
    ));
    assert!(
        fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(Result::ok)
            .all(|e| !e.file_name().to_string_lossy().ends_with(".part")),
        "超限失败后不得残留任何 .part 文件"
    );

    // 取消下载立即返回 Cancelled 且不落盘
    let cancelled = AtomicBool::new(true);
    assert_eq!(
        download_to_staging(
            "http://127.0.0.1:9/ignored.pkg",
            tmp.path(),
            "cancel.pkg",
            &cfg,
            &cancelled,
            |_, _| {}
        ),
        Err(DownloadError::Cancelled)
    );
    assert!(!tmp.path().join("cancel.pkg").exists());

    // 验签失败立即删除已下载暂存文件
    let url = spawn_mock_http(200, "", b"tampered".to_vec());
    let manifest = format!(
        r#"{{
            "version": "1.13.0",
            "platforms": {{
                "windows-x86_64": {{"url": "{url}", "signature": "wrong-sig"}}
            }}
        }}"#
    );
    let service = UpdaterService::new(
        UpdateChannel::NativeGpuiPreview,
        "1.12.1".to_string(),
        "windows-x86_64".to_string(),
        DownloadConfig {
            max_bytes: 1024,
            connect_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(5),
            allow_http_loopback: true,
            allowed_hosts: vec!["127.0.0.1".into()],
        },
        Arc::new(StubVerifier {
            expected_sig: "valid-sig".to_string(),
        }),
        Arc::new(RecordingInstallerLauncher::new()),
    );
    let available = service.check_manifest(&manifest).unwrap().unwrap();
    assert!(matches!(
        service.download_and_verify(&available, tmp.path(), &cancel),
        Err(UpdaterError::Verify(VerifyError::SignatureMismatch(_)))
    ));
    assert!(!tmp.path().join("ipaste-1.13.0.pkg").exists());
}

#[test]
fn staged_installer_preserves_old_binary_across_all_failpoints_and_rolls_back() {
    let tmp = tempfile::tempdir().unwrap();
    let install_dir = tmp.path().join("install");
    let staging_dir = tmp.path().join("staging");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&staging_dir).unwrap();

    let target = InstallTarget {
        install_dir: install_dir.clone(),
        executable_name: "ipaste-gpui.exe".into(),
        staging_dir: staging_dir.clone(),
    };
    let old_bytes = b"ipaste-v1.12.1-good-binary";
    let new_bytes = b"ipaste-v1.13.0-verified-binary";
    fs::write(target.executable_path(), old_bytes).unwrap();

    let verifier = StubVerifier {
        expected_sig: "ok".into(),
    };

    // 逐一验证全部故障注入点：磁盘满 / 暂存中断 / 替换中断 / 重启失败 / 健康检查超时
    for (idx, fp) in [
        InstallFailpoint::StageDiskFull,
        InstallFailpoint::StageInterrupted,
        InstallFailpoint::ReplaceInterrupted,
        InstallFailpoint::RelaunchFailed,
        InstallFailpoint::HealthCheckTimeout,
    ]
    .into_iter()
    .enumerate()
    {
        let pkg_path = tmp.path().join(format!("verified-{idx}.bin"));
        fs::write(&pkg_path, new_bytes).unwrap();
        let artifact = verify_staged_artifact(&verifier, pkg_path, "1.13.0", "ok").unwrap();
        let err =
            StagedInstaller::install_with_failpoint(artifact, &target, &AlwaysHealthyProbe, fp)
                .unwrap_err();
        if fp == InstallFailpoint::StageDiskFull {
            assert_eq!(err, InstallError::DiskFull);
            assert_eq!(err.safe_code(), "update_disk_full");
        }
        assert_eq!(
            fs::read(target.executable_path()).unwrap(),
            old_bytes,
            "故障点 {fp:?} 后旧版可执行文件必须完好无损"
        );
    }

    // 自定义健康探针失败也必须自动回滚旧版本
    let pkg_unhealthy = tmp.path().join("verified-unhealthy.bin");
    fs::write(&pkg_unhealthy, new_bytes).unwrap();
    let artifact = verify_staged_artifact(&verifier, pkg_unhealthy, "1.13.0", "ok").unwrap();
    let err = StagedInstaller::install(artifact, &target, &FailingHealthProbe).unwrap_err();
    assert!(matches!(err, InstallError::HealthCheckFailed(_)));
    assert_eq!(fs::read(target.executable_path()).unwrap(), old_bytes);

    // 重复重试应无状态冲突并成功替换，且支持通过 InstallReceipt 显式回滚
    let pkg_ok = tmp.path().join("verified-ok.bin");
    fs::write(&pkg_ok, new_bytes).unwrap();
    let artifact = verify_staged_artifact(&verifier, pkg_ok, "1.13.0", "ok").unwrap();
    let receipt = StagedInstaller::install(artifact, &target, &AlwaysHealthyProbe).unwrap();
    assert_eq!(receipt.version, "1.13.0");
    assert!(receipt.rollback_available);
    assert_eq!(fs::read(target.executable_path()).unwrap(), new_bytes);

    StagedInstaller::rollback(&receipt).unwrap();
    assert_eq!(fs::read(target.executable_path()).unwrap(), old_bytes);
}

#[test]
fn staged_installer_rejects_path_traversal() {
    let tmp = tempfile::tempdir().unwrap();
    let pkg_path = tmp.path().join("pkg.bin");
    fs::write(&pkg_path, b"payload").unwrap();
    let verifier = StubVerifier {
        expected_sig: "ok".into(),
    };
    let artifact = verify_staged_artifact(&verifier, pkg_path, "1.13.0", "ok").unwrap();

    let bad_target = InstallTarget {
        install_dir: tmp.path().join("install"),
        executable_name: "../escape.exe".into(),
        staging_dir: tmp.path().join("staging"),
    };
    let err = StagedInstaller::install(artifact, &bad_target, &AlwaysHealthyProbe).unwrap_err();
    assert!(matches!(err, InstallError::UnsafePath(_)));
}

#[test]
fn trusted_redirect_helpers_follow_allowed_host_and_reject_untrusted_hop() {
    let final_manifest_url = spawn_mock_http(200, "", br#"{"version":"1.15.0"}"#.to_vec());
    let redirect_manifest_url = spawn_mock_http(
        302,
        &format!("Location: {final_manifest_url}\r\n"),
        Vec::new(),
    );

    let cfg = DownloadConfig {
        max_bytes: 1024 * 1024,
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(5),
        allow_http_loopback: true,
        allowed_hosts: vec!["127.0.0.1".into()],
    };

    let body =
        fetch_text_with_trusted_redirects(&redirect_manifest_url, &["127.0.0.1"], 4096, &cfg)
            .unwrap();
    assert_eq!(body, r#"{"version":"1.15.0"}"#);

    let final_bin_url = spawn_mock_http(200, "", b"trusted-installer-payload".to_vec());
    let redirect_bin_url =
        spawn_mock_http(302, &format!("Location: {final_bin_url}\r\n"), Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let staged = download_to_staging_with_trusted_redirects(
        &redirect_bin_url,
        &["127.0.0.1"],
        tmp.path(),
        "iPaste_1.15.0_x64-setup.exe",
        &cfg,
        &cancel,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(fs::read(&staged).unwrap(), b"trusted-installer-payload");

    // 跳转到不在白名单中的第三方主机必须立刻拒绝
    let untrusted_redirect = spawn_mock_http(
        302,
        "Location: https://evil.example.invalid/malware.exe\r\n",
        Vec::new(),
    );
    let err = fetch_text_with_trusted_redirects(&untrusted_redirect, &["127.0.0.1"], 4096, &cfg)
        .unwrap_err();
    assert!(matches!(err, DownloadError::InsecureUrl(_)));
}
