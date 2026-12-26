//! 受限流式下载器：HTTPS + 主机白名单、禁用自动重定向、无凭据请求、最大字节上限、可取消与失败/取消即清理暂存文件。

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use thiserror::Error;

use crate::manifest::validate_update_url_with_hosts;

pub const DEFAULT_MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;
static PART_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct DownloadConfig {
    pub max_bytes: u64,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub allow_http_loopback: bool,
    /// 可选允许的更新源主机白名单（为空时不额外限制主机，但仍强制 HTTPS 与无内嵌凭据）。
    pub allowed_hosts: Vec<String>,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_UPDATE_BYTES,
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(120),
            allow_http_loopback: false,
            allowed_hosts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DownloadError {
    #[error("更新下载地址不安全：{0}")]
    InsecureUrl(String),
    #[error("拒绝自动重定向（HTTP {0}）")]
    RedirectRejected(u16),
    #[error("下载失败（HTTP {0}）")]
    HttpStatus(u16),
    #[error("更新包体积超限：{actual} > {limit} 字节")]
    SizeExceeded { actual: u64, limit: u64 },
    #[error("下载已取消")]
    Cancelled,
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("写入暂存文件失败：{0}")]
    Io(String),
}

pub fn download_to_staging<F>(
    url: &str,
    staging_dir: &Path,
    file_name: &str,
    config: &DownloadConfig,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, DownloadError>
where
    F: FnMut(u64, Option<u64>),
{
    let host_refs: Vec<&str> = config.allowed_hosts.iter().map(String::as_str).collect();
    validate_update_url_with_hosts(url, &host_refs, config.allow_http_loopback)
        .map_err(|e| DownloadError::InsecureUrl(e.to_string()))?;
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains("..")
    {
        return Err(DownloadError::Io("非法暂存文件名".into()));
    }
    fs::create_dir_all(staging_dir).map_err(|e| DownloadError::Io(e.to_string()))?;

    // 显式禁用重定向与代理，不附加任何 Cookie / Authorization / API Key。
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(config.connect_timeout)
        .timeout(config.request_timeout)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(|e| DownloadError::Network(e.to_string()))?;

    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| DownloadError::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        return Err(DownloadError::RedirectRejected(status));
    }
    if !(200..300).contains(&status) {
        return Err(DownloadError::HttpStatus(status));
    }

    let total_bytes = resp.content_length();
    if let Some(total) = total_bytes {
        if total > config.max_bytes {
            return Err(DownloadError::SizeExceeded {
                actual: total,
                limit: config.max_bytes,
            });
        }
    }

    // 每次下载使用独立临时后缀，确保重复重试绝不与上次中断残留冲突。
    let nonce = PART_NONCE.fetch_add(1, Ordering::Relaxed);
    let part_path = staging_dir.join(format!("{file_name}.{nonce}.part"));
    let mut file = File::create(&part_path).map_err(|e| DownloadError::Io(e.to_string()))?;
    let mut downloaded: u64 = 0;
    let mut buf = [0u8; 16 * 1024];

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::Cancelled);
        }
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err(DownloadError::Network(err.to_string()));
            }
        };
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > config.max_bytes {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::SizeExceeded {
                actual: downloaded,
                limit: config.max_bytes,
            });
        }
        if let Err(err) = file.write_all(&buf[..n]) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::Io(err.to_string()));
        }
        on_progress(downloaded, total_bytes);
    }

    file.sync_all()
        .map_err(|e| DownloadError::Io(e.to_string()))?;
    drop(file);

    let final_path = staging_dir.join(file_name);
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        DownloadError::Io(e.to_string())
    })?;
    Ok(final_path)
}

/// 受限跨跳 HTTPS 文本拉取（用于 GitHub Releases `latest.json` 等存在受信任 CDN 302 跳转的更新清单）：
/// - 每跳强制校验 HTTPS（或测试 loopback）与显式主机白名单；
/// - 最多跟随 5 跳，绝不附带 Cookie / Authorization；
/// - 遵循系统/环境代理设置（仅在 `allow_http_loopback` 测试配置下禁用），
///   使处于系统代理/公司代理后的用户也能检查与下载更新；
/// - 限制最大响应字节数，防内存放大。
pub fn fetch_text_with_trusted_redirects(
    url: &str,
    allowed_hosts: &[&str],
    max_bytes: usize,
    config: &DownloadConfig,
) -> Result<String, DownloadError> {
    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(config.connect_timeout)
        .timeout(config.request_timeout)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("iPaste-Updater");
    if config.allow_http_loopback {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| DownloadError::Network(e.to_string()))?;

    let mut current_url = url.to_string();
    for _hop in 0..=5 {
        validate_update_url_with_hosts(&current_url, allowed_hosts, config.allow_http_loopback)
            .map_err(|e| DownloadError::InsecureUrl(e.to_string()))?;

        let mut resp = client
            .get(&current_url)
            .send()
            .map_err(|e| DownloadError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(DownloadError::RedirectRejected(status))?;
            current_url = resolve_redirect_url(&current_url, loc)?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(DownloadError::HttpStatus(status));
        }

        let mut body = Vec::new();
        let mut buf = [0u8; 8 * 1024];
        loop {
            let n = resp
                .read(&mut buf)
                .map_err(|e| DownloadError::Network(e.to_string()))?;
            if n == 0 {
                break;
            }
            if body.len().saturating_add(n) > max_bytes {
                return Err(DownloadError::SizeExceeded {
                    actual: (body.len() + n) as u64,
                    limit: max_bytes as u64,
                });
            }
            body.extend_from_slice(&buf[..n]);
        }
        return String::from_utf8(body)
            .map_err(|e| DownloadError::Network(format!("清单非有效 UTF-8：{e}")));
    }

    Err(DownloadError::RedirectRejected(302))
}

/// 受限白名单跳转流式下载（用于 GitHub Releases → `objects.githubusercontent.com` / R2 下载更新包）。
pub fn download_to_staging_with_trusted_redirects<F>(
    url: &str,
    allowed_hosts: &[&str],
    staging_dir: &Path,
    file_name: &str,
    config: &DownloadConfig,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, DownloadError>
where
    F: FnMut(u64, Option<u64>),
{
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains("..")
    {
        return Err(DownloadError::Io("非法暂存文件名".into()));
    }
    fs::create_dir_all(staging_dir).map_err(|e| DownloadError::Io(e.to_string()))?;

    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(config.connect_timeout)
        .timeout(config.request_timeout)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("iPaste-Updater");
    if config.allow_http_loopback {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| DownloadError::Network(e.to_string()))?;

    let mut current_url = url.to_string();
    let mut final_resp = None;
    for _hop in 0..=5 {
        validate_update_url_with_hosts(&current_url, allowed_hosts, config.allow_http_loopback)
            .map_err(|e| DownloadError::InsecureUrl(e.to_string()))?;
        if cancel_flag.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        let resp = client
            .get(&current_url)
            .send()
            .map_err(|e| DownloadError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(DownloadError::RedirectRejected(status))?;
            current_url = resolve_redirect_url(&current_url, loc)?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(DownloadError::HttpStatus(status));
        }
        final_resp = Some(resp);
        break;
    }

    let mut resp = final_resp.ok_or(DownloadError::RedirectRejected(302))?;
    let total_bytes = resp.content_length();
    if let Some(total) = total_bytes {
        if total > config.max_bytes {
            return Err(DownloadError::SizeExceeded {
                actual: total,
                limit: config.max_bytes,
            });
        }
    }

    let nonce = PART_NONCE.fetch_add(1, Ordering::Relaxed);
    let part_path = staging_dir.join(format!("{file_name}.{nonce}.part"));
    let mut file = File::create(&part_path).map_err(|e| DownloadError::Io(e.to_string()))?;
    let mut downloaded: u64 = 0;
    let mut buf = [0u8; 16 * 1024];

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::Cancelled);
        }
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err(DownloadError::Network(err.to_string()));
            }
        };
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > config.max_bytes {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::SizeExceeded {
                actual: downloaded,
                limit: config.max_bytes,
            });
        }
        if let Err(err) = file.write_all(&buf[..n]) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::Io(err.to_string()));
        }
        on_progress(downloaded, total_bytes);
    }

    file.sync_all()
        .map_err(|e| DownloadError::Io(e.to_string()))?;
    drop(file);

    let final_path = staging_dir.join(file_name);
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        DownloadError::Io(e.to_string())
    })?;
    Ok(final_path)
}

fn resolve_redirect_url(base_url: &str, location: &str) -> Result<String, DownloadError> {
    let trimmed = location.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Ok(trimmed.to_string());
    }
    if trimmed.starts_with('/') {
        let scheme_end = base_url
            .find("://")
            .ok_or_else(|| DownloadError::InsecureUrl(base_url.to_string()))?;
        let after_scheme = &base_url[scheme_end + 3..];
        let host_end = after_scheme.find('/').unwrap_or(after_scheme.len());
        let origin = &base_url[..scheme_end + 3 + host_end];
        return Ok(format!("{origin}{trimmed}"));
    }
    Err(DownloadError::InsecureUrl(trimmed.to_string()))
}
