//! 受限流式下载器：HTTPS 策略、禁用自动重定向、最大字节上限、可取消与失败/取消即清理暂存文件。

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use thiserror::Error;

use crate::manifest::validate_update_url;

pub const DEFAULT_MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct DownloadConfig {
    pub max_bytes: u64,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub allow_http_loopback: bool,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_UPDATE_BYTES,
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(120),
            allow_http_loopback: false,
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
    validate_update_url(url, config.allow_http_loopback)
        .map_err(|e| DownloadError::InsecureUrl(e.to_string()))?;
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    fs::create_dir_all(staging_dir).map_err(|e| DownloadError::Io(e.to_string()))?;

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

    let part_path = staging_dir.join(format!("{file_name}.part"));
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
    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        DownloadError::Io(e.to_string())
    })?;
    Ok(final_path)
}
