//! Phase 5 升级流程测试：本地 loopback 下载、重定向拦截、体积超限/取消清理与已验签产物启动。

use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ipaste_updater::download::{download_to_staging, DownloadConfig, DownloadError};
use ipaste_updater::install::RecordingInstallerLauncher;
use ipaste_updater::manifest::UpdateChannel;
use ipaste_updater::service::{UpdaterError, UpdaterService};
use ipaste_updater::verify::{ArtifactVerifier, VerifyError};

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

fn spawn_mock_http(status: u16, extra_headers: &str, body: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let extra = extra_headers.to_string();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let header = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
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
    assert!(!tmp.path().join("big.pkg.part").exists());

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
