//! 真实应用内更新运行时：受限白名单拉取 `latest.json`、流式下载、minisign 密码学验签与版本防降级，
//! 以及面向 Windows NSIS（`/P /UPDATE`）和 macOS `.app.tar.gz` 的原生安全安装交接。

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use ipaste_updater::download::{
    download_to_staging_with_trusted_redirects, fetch_text_with_trusted_redirects, DownloadConfig,
};
use ipaste_updater::manifest::{evaluate_manifest, AvailableUpdate, MAX_MANIFEST_BYTES};
use ipaste_updater::verify::{verify_staged_artifact, MinisignVerifier, VerifiedArtifact};

/// 与旧 Tauri `src-tauri/tauri.conf.json` 完全一致的发布公钥，确保 v1.13.0 → v1.14.0+ 无缝续签。
pub const PRODUCTION_UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IERENTFGRUE2NUEyRjAxMDQKUldRRUFTOWFwdjVSM1NGTTZOaUl2UlJFQVZBUEx1a3ZGY0JGcThINzc4TnF5RHdvcVh1R256NWQK";

/// 默认 GitHub Releases 最新更新清单地址。
pub const GITHUB_LATEST_MANIFEST_URL: &str =
    "https://github.com/huangsheng6668/iPaste/releases/latest/download/latest.json";

/// 可选编译期注入的 Cloudflare R2 镜像更新清单地址。
pub const COMPILE_TIME_R2_MANIFEST_URL: Option<&str> = option_env!("IPASTE_UPDATER_R2_ENDPOINT");

const BASE_TRUSTED_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

/// 返回当前构建对应的 `latest.json` 平台键名（与旧 Tauri / `finalize-release.mjs` 对齐）。
pub const fn current_updater_platform_key() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x86_64"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "darwin-aarch64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "darwin-x86_64"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    )))]
    {
        "unknown"
    }
}

fn candidate_endpoints() -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(r2) = COMPILE_TIME_R2_MANIFEST_URL {
        let trimmed = r2.trim();
        if trimmed.starts_with("https://") {
            urls.push(trimmed.to_string());
        }
    }
    urls.push(GITHUB_LATEST_MANIFEST_URL.to_string());
    urls
}

fn extract_https_host(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.split(':').next()?.trim().to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn build_trusted_hosts(endpoints: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = BASE_TRUSTED_HOSTS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    for ep in endpoints {
        if let Some(h) = extract_https_host(ep) {
            if !hosts.iter().any(|x| x.eq_ignore_ascii_case(&h)) {
                hosts.push(h);
            }
        }
    }
    hosts
}

/// 检查远端是否有更高版本的签名更新。
pub fn check_for_updates(current_version: &str) -> Result<Option<AvailableUpdate>, String> {
    let endpoints = candidate_endpoints();
    let trusted_hosts = build_trusted_hosts(&endpoints);
    let host_refs: Vec<&str> = trusted_hosts.iter().map(String::as_str).collect();
    let cfg = DownloadConfig {
        connect_timeout: Duration::from_secs(10),
        request_timeout: Duration::from_secs(20),
        ..DownloadConfig::default()
    };

    let mut last_err = None;
    for url in &endpoints {
        match fetch_text_with_trusted_redirects(url, &host_refs, MAX_MANIFEST_BYTES, &cfg) {
            Ok(raw_json) => {
                return evaluate_manifest(
                    &raw_json,
                    current_version,
                    current_updater_platform_key(),
                    false,
                )
                .map_err(|e| e.to_string());
            }
            Err(err) => {
                last_err = Some(err.to_string());
            }
        }
    }
    Err(last_err.unwrap_or_else(|| "无法连接更新服务器".to_string()))
}

/// 下载并密码学验签目标安装包，返回已通过 minisign 与 `version:` 绑定的 `VerifiedArtifact`。
pub fn download_and_verify_update<F>(
    update: &AvailableUpdate,
    staging_dir: &Path,
    cancel_flag: &AtomicBool,
    on_progress: F,
) -> Result<VerifiedArtifact, String>
where
    F: FnMut(u64, Option<u64>),
{
    let endpoints = candidate_endpoints();
    let mut trusted_hosts = build_trusted_hosts(&endpoints);
    if let Some(h) = extract_https_host(&update.url) {
        if !trusted_hosts.iter().any(|x| x.eq_ignore_ascii_case(&h)) {
            trusted_hosts.push(h);
        }
    }
    let host_refs: Vec<&str> = trusted_hosts.iter().map(String::as_str).collect();
    let cfg = DownloadConfig::default();

    let file_name = if cfg!(target_os = "windows") {
        format!("iPaste_{}_x64-setup.exe", update.version)
    } else {
        format!("iPaste_{}.app.tar.gz", update.version)
    };

    let staged = download_to_staging_with_trusted_redirects(
        &update.url,
        &host_refs,
        staging_dir,
        &file_name,
        &cfg,
        cancel_flag,
        on_progress,
    )
    .map_err(|e| e.to_string())?;

    let verifier = MinisignVerifier::new(PRODUCTION_UPDATER_PUBKEY.to_string());
    verify_staged_artifact(&verifier, staged, &update.version, &update.signature)
        .map_err(|e| e.to_string())
}

/// 对已验签安装包执行原生平台安装/重启（调用前宿主应先执行 `AppContext::shutdown()` 释放库与锁）。
pub fn launch_verified_update_installer(artifact: &VerifiedArtifact) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new(artifact.path())
            .args(["/P", "/UPDATE"])
            .spawn()
            .map_err(|e| format!("启动 Windows 安装程序失败：{e}"))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        install_macos_verified_tarball(artifact.path())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = artifact;
        Err("当前平台暂不支持自动应用更新".to_string())
    }
}

#[cfg(target_os = "macos")]
fn install_macos_verified_tarball(tarball_path: &Path) -> Result<(), String> {
    use flate2::read::GzDecoder;
    use std::fs::{self, File};
    use tar::Archive;

    let current_exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径：{e}"))?;
    let app_bundle = current_exe
        .parent() // MacOS
        .and_then(|p| p.parent()) // Contents
        .and_then(|p| p.parent()) // iPaste.app
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
        .map(PathBuf::from)
        .ok_or_else(|| "当前进程未运行于 .app 包内，请手动解压安装更新".to_string())?;

    let parent_dir = app_bundle
        .parent()
        .ok_or_else(|| "无法解析应用父目录".to_string())?;
    let stage_dir = parent_dir.join(format!(".ipaste-update-stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| format!("创建暂存解压目录失败：{e}"))?;

    let file = File::open(tarball_path).map_err(|e| format!("打开更新归档失败：{e}"))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);
    archive
        .unpack(&stage_dir)
        .map_err(|e| format!("解压 macOS 更新包失败：{e}"))?;

    let new_app = stage_dir.join("iPaste.app");
    if !new_app.is_dir() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err("更新归档缺少 iPaste.app 根目录".to_string());
    }

    let backup_app = parent_dir.join(format!(".iPaste.app.prev-{}", std::process::id()));
    let _ = fs::remove_dir_all(&backup_app);
    fs::rename(&app_bundle, &backup_app).map_err(|e| {
        let _ = fs::remove_dir_all(&stage_dir);
        format!("备份旧版应用失败：{e}")
    })?;

    if let Err(err) = fs::rename(&new_app, &app_bundle) {
        let _ = fs::rename(&backup_app, &app_bundle);
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!("替换应用包失败（已回滚旧版）：{err}"));
    }

    let _ = fs::remove_dir_all(&stage_dir);
    let _ = fs::remove_dir_all(&backup_app);

    let _ = std::process::Command::new("open")
        .args(["-n", &app_bundle.to_string_lossy()])
        .spawn();
    Ok(())
}

/// 默认暂存下载目录（独立于数据库目录，失败即清理）。
pub fn default_update_staging_dir() -> PathBuf {
    std::env::temp_dir().join("ipaste-update-staging")
}
