//! Paddle 模型安装源：线上清单适配、HTTPS 流式下载、清单缓存与安装状态查询。
//!
//! 布局约定：线上清单的 `path`（如 `paddle/fast/det.mnn`）原样作为 `relative_path`，
//! 安装根即 `ocr_root`，文件因此落在引擎期望的 `ocr/paddle/{mode}/` 目录下。

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ipaste_core::model::OcrMode;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::engine::paths::{
    paddle_model_paths_under, PADDLE_CHARSET_FILE, PADDLE_ENGINE_ID, PADDLE_MODEL_DIR,
};
use crate::installer::manifest::{
    validate_model_manifest, InstallError, ModelManifest, ModelManifestFile,
};
use crate::installer::paths::{ensure_target_within_root, validate_relative_path};
use crate::installer::{install_with_cache, InstalledModel, ModelArtifactFetcher};

/// GitHub Release 兜底清单源：tag 必须与模型发布流程创建的 `ipaste-ocr-windows-v2` 一致。
pub const PADDLE_GITHUB_RELEASE_BASE_URL: &str =
    "https://github.com/huangsheng6668/iPaste/releases/download/ipaste-ocr-windows-v2/";
/// 原生清单的目标平台标识（`validate_model_manifest` 只接受这一拼写）。
pub const PADDLE_TARGET: &str = "windows-x86_64";
/// 线上清单声明的平台字符串，与 `PADDLE_TARGET` 拼写不同，由适配层映射。
pub const PADDLE_PUBLISHED_PLATFORM: &str = "windows-x64";

/// 线上清单文件名（不含扩展名），与 base_url 拼接成完整清单地址。
const PUBLISHED_MANIFEST_NAME: &str = "ipaste-ocr-windows-x64";
/// 安装成功后写入模式目录的清单缓存文件名。
const MANIFEST_CACHE_FILE: &str = "manifest.json";
/// 单个模型文件下载硬上限（线上 best 约 21 MB，64 MiB 留足余量并挡住异常响应）。
const MAX_MODEL_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// 清单响应体硬上限。
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
/// 清单请求总超时；模型文件走 `HttpFetcher::new` 传入的 `request_timeout`。
const MANIFEST_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
/// 期望的模型文件布局：`(role, 文件名)`，顺序即转换后清单的文件顺序。
const PADDLE_LAYOUT: [(&str, &str); 3] = [
    ("det-model", "det.mnn"),
    ("rec-model", "rec.mnn"),
    ("charset", PADDLE_CHARSET_FILE),
];

/// 线上发布的清单结构（`engine` 包裹，字段 camelCase）。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedManifest {
    pub engine: PublishedEngine,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedEngine {
    pub id: String,
    pub version: String,
    pub platform: String,
    #[serde(default)]
    pub mode: Option<String>,
    pub base_url: String,
    pub files: Vec<PublishedFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedFile {
    pub role: String,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// 可选绝对下载地址覆盖；Paddle 模型一律忽略，地址由 `file_download_url` 得出。
    #[serde(default)]
    pub url: Option<String>,
    /// 压缩包标记；v2 模型为裸文件，出现即拒绝。
    #[serde(default)]
    pub archive: Option<String>,
}

/// 单个 OCR 模式的模型安装状态，以 `ocr_root/paddle/{mode}/manifest.json` 缓存为准。
#[derive(Debug, Clone, PartialEq)]
pub struct OcrModelStatus {
    pub mode: OcrMode,
    pub installed: bool,
    pub engine_version: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub missing_files: Vec<String>,
}

/// 清单获取端口：入参为清单 URL，逐源调用直到成功。
pub type ManifestFetcher<'a> = &'a dyn Fn(&str) -> Result<ModelManifest, InstallError>;

/// `{base}ipaste-ocr-windows-x64-{mode}.json`；base 缺少结尾 `/` 时补上。
pub fn manifest_url_for_base(base_url: &str, mode: OcrMode) -> String {
    format!(
        "{}{PUBLISHED_MANIFEST_NAME}-{}.json",
        base_url_with_slash(base_url),
        mode.as_db_str()
    )
}

/// 清单源列表：extra 在前、GitHub 兜底在最后，跳过空白项并按完整 URL 去重。
pub fn manifest_sources(extra_base_urls: &[String], mode: OcrMode) -> Vec<String> {
    let mut urls = Vec::new();
    for base_url in extra_base_urls {
        if base_url.trim().is_empty() {
            continue;
        }
        push_unique(&mut urls, manifest_url_for_base(base_url, mode));
    }
    push_unique(
        &mut urls,
        manifest_url_for_base(PADDLE_GITHUB_RELEASE_BASE_URL, mode),
    );
    urls
}

/// 模型文件下载地址：base 去掉所有结尾 `/` 后接 `/` 与线上清单的 `path`。
pub fn file_download_url(base_url: &str, relative_path: &str) -> String {
    format!("{}/{relative_path}", base_url.trim_end_matches('/'))
}

/// 线上清单转换为原生 `ModelManifest`；布局、角色、文件名、路径全部符合预期才通过。
///
/// 错误映射：平台不符 → `UnknownTarget`；`baseUrl` 非 HTTPS → `InsecureUrl`；无文件 →
/// `EmptyManifest`；压缩包 → `ArchiveDisallowed`；文件名/路径不安全 → `UnsafePath`；
/// 引擎或模式不符、文件布局与预期不一致 → `DownloadFailed`（该源清单不可用，应换下一个源）。
pub fn published_manifest_to_model_manifest(
    published: &PublishedManifest,
    expected_mode: OcrMode,
) -> Result<ModelManifest, InstallError> {
    let engine = &published.engine;
    if engine.id != PADDLE_ENGINE_ID {
        return Err(InstallError::DownloadFailed(format!(
            "清单引擎不受支持：{}",
            engine.id
        )));
    }
    if let Some(mode) = engine.mode.as_deref() {
        if mode != expected_mode.as_db_str() {
            return Err(InstallError::DownloadFailed(format!(
                "清单模式不匹配：{mode}"
            )));
        }
    }
    if engine.platform != PADDLE_PUBLISHED_PLATFORM {
        return Err(InstallError::UnknownTarget(engine.platform.clone()));
    }
    if !engine.base_url.trim().starts_with("https://") {
        return Err(InstallError::InsecureUrl);
    }
    if engine.files.is_empty() {
        return Err(InstallError::EmptyManifest);
    }
    if engine.files.len() != PADDLE_LAYOUT.len() {
        return Err(InstallError::DownloadFailed(format!(
            "清单文件数不符合预期：{}",
            engine.files.len()
        )));
    }

    let mode_dir = format!("{PADDLE_MODEL_DIR}/{}", expected_mode.as_db_str());
    let mut files = Vec::with_capacity(PADDLE_LAYOUT.len());
    for (role, expected_name) in PADDLE_LAYOUT {
        let mut matched = engine.files.iter().filter(|file| file.role == role);
        let file = matched
            .next()
            .ok_or_else(|| InstallError::DownloadFailed(format!("清单缺少 {role} 文件")))?;
        if matched.next().is_some() {
            return Err(InstallError::DownloadFailed(format!(
                "清单存在重复的 {role} 文件"
            )));
        }
        validate_published_file(file, expected_name, &mode_dir)?;
        files.push(ModelManifestFile {
            name: file.name.clone(),
            relative_path: file.path.clone(),
            role: file.role.clone(),
            size: file.size,
            sha256: file.sha256.clone(),
            archive: None,
        });
    }

    let manifest = ModelManifest {
        engine: PADDLE_ENGINE_ID.to_string(),
        version: engine.version.clone(),
        target: PADDLE_TARGET.to_string(),
        base_url: engine.base_url.clone(),
        files,
    };
    validate_model_manifest(&manifest, PADDLE_TARGET)?;
    Ok(manifest)
}

/// 校验单个线上文件条目：文件名与路径安全、不带压缩包，且与角色的期望文件名和模式目录一致。
fn validate_published_file(
    file: &PublishedFile,
    expected_name: &str,
    mode_dir: &str,
) -> Result<(), InstallError> {
    if file.name.contains('/') || file.name.contains('\\') || file.name.contains("..") {
        return Err(InstallError::UnsafePath(file.name.clone()));
    }
    validate_relative_path(&file.path)?;
    if file.archive.is_some() {
        return Err(InstallError::ArchiveDisallowed(file.name.clone()));
    }
    if file.name != expected_name {
        return Err(InstallError::DownloadFailed(format!(
            "{} 文件名不符合预期：{}",
            file.role, file.name
        )));
    }
    let expected_path = format!("{mode_dir}/{}", file.name);
    if file.path != expected_path {
        return Err(InstallError::DownloadFailed(format!(
            "{} 路径不符合预期：{}",
            file.role, file.path
        )));
    }
    Ok(())
}

/// 分块读取并做长度约束：超出 `max_bytes` 立即中止；`expected_size` 大于 0 时实际字节数必须相等
/// （为 0 表示长度未知，仅受上限约束）。每读一块调用一次 `on_progress(已读, expected_size)`。
pub fn read_limited(
    reader: impl Read,
    expected_size: u64,
    max_bytes: u64,
    on_progress: &dyn Fn(u64, u64),
) -> Result<Vec<u8>, InstallError> {
    read_with_cancel(
        reader,
        expected_size,
        max_bytes,
        on_progress,
        &AtomicBool::new(false),
    )
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), InstallError> {
    if cancel.load(Ordering::Acquire) {
        Err(InstallError::Cancelled)
    } else {
        Ok(())
    }
}

fn read_with_cancel(
    mut reader: impl Read,
    expected_size: u64,
    max_bytes: u64,
    on_progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> Result<Vec<u8>, InstallError> {
    if expected_size > max_bytes {
        return Err(InstallError::DownloadFailed(format!(
            "文件声明大小超过单文件上限：{expected_size} 字节"
        )));
    }
    let mut buffer = [0_u8; 64 * 1024];
    let mut body = Vec::new();
    let mut read_bytes = 0_u64;
    loop {
        check_cancelled(cancel)?;
        // 多读一个字节即能发现超长响应，不为小文件继续读完整个请求。
        let limit = if expected_size == 0 {
            max_bytes
        } else {
            expected_size
        };
        let remaining = (limit - read_bytes)
            .saturating_add(1)
            .min(buffer.len() as u64);
        let read = reader.read(&mut buffer[..remaining as usize]);
        check_cancelled(cancel)?;
        let read = read.map_err(|error| InstallError::DownloadFailed(error.to_string()))?;
        if read == 0 {
            break;
        }
        read_bytes = read_bytes.saturating_add(read as u64);
        if read_bytes > max_bytes {
            return Err(InstallError::DownloadFailed(format!(
                "下载内容超过单文件上限：{max_bytes} 字节"
            )));
        }
        if expected_size > 0 && read_bytes > expected_size {
            return Err(InstallError::SizeMismatch {
                expected: expected_size,
                actual: read_bytes,
            });
        }
        body.extend_from_slice(&buffer[..read]);
        on_progress(read_bytes, expected_size);
    }
    if expected_size > 0 && read_bytes != expected_size {
        return Err(InstallError::SizeMismatch {
            expected: expected_size,
            actual: read_bytes,
        });
    }
    Ok(body)
}

/// 模型清单与文件下载器（阻塞 HTTP）。
///
/// 客户端保留 reqwest 默认代理行为以遵循系统/环境代理（本应用用户常处于代理之后），
/// 并保留默认重定向（GitHub Release 资产会跳转到对象存储）。云端 OCR 客户端的
/// `no_proxy` 与禁用重定向是其自身安全需求，不适用于这里。
pub struct HttpFetcher {
    cancel: Arc<AtomicBool>,
    manifest_client: reqwest::blocking::Client,
    file_client: reqwest::blocking::Client,
    on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    /// 测试注入点：存在时跳过 HTTPS 直接返回字节，保证单测不联网。
    #[cfg(test)]
    fixture: Option<TestFileTransport>,
}

/// 测试注入的下载实现，入参为下载 URL。
#[cfg(test)]
type TestFileTransport = Arc<dyn Fn(&str) -> Result<Vec<u8>, InstallError> + Send + Sync>;

impl HttpFetcher {
    /// `request_timeout` 只作用于模型文件下载；清单请求固定使用 8 秒总超时。
    /// 回调入参为当前模式全部文件的 `(累计已读字节, 清单总大小)`。
    pub fn new(
        connect_timeout: Duration,
        request_timeout: Duration,
        on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    ) -> Result<Self, InstallError> {
        let build = |timeout: Duration| {
            reqwest::blocking::Client::builder()
                .connect_timeout(connect_timeout)
                .timeout(timeout)
                .build()
                .map_err(|error| InstallError::DownloadFailed(error.to_string()))
        };
        Ok(Self {
            cancel: Arc::new(AtomicBool::new(false)),
            manifest_client: build(MANIFEST_REQUEST_TIMEOUT)?,
            file_client: build(request_timeout)?,
            on_progress,
            #[cfg(test)]
            fixture: None,
        })
    }

    /// 阻塞请求在返回或超时后检查取消，响应体每次读块前后均检查。
    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = cancel;
        self
    }

    /// 拉取并转换清单：非 HTTPS 地址直接拒绝，响应体限长，转换时严格校验线上布局。
    pub fn fetch_manifest(
        &self,
        url: &str,
        expected_mode: OcrMode,
    ) -> Result<ModelManifest, InstallError> {
        check_cancelled(&self.cancel)?;
        if !url.trim().starts_with("https://") {
            return Err(InstallError::InsecureUrl);
        }
        let response = self
            .manifest_client
            .get(url)
            .send()
            .map_err(|error| InstallError::DownloadFailed(error.to_string()))?;
        if !response.status().is_success() {
            return Err(InstallError::DownloadFailed(format!(
                "HTTP {}",
                response.status().as_u16()
            )));
        }
        let declared_size = response.content_length().unwrap_or(0);
        let body = read_with_cancel(
            response,
            declared_size,
            MAX_MANIFEST_BYTES,
            &|_, _| {},
            &self.cancel,
        )?;
        let published: PublishedManifest = serde_json::from_slice(&body)
            .map_err(|error| InstallError::DownloadFailed(format!("无法解析模型清单：{error}")))?;
        published_manifest_to_model_manifest(&published, expected_mode)
    }

    /// 下载单个模型文件：非 2xx 状态、超限、长度与清单不符均报错。
    fn download_file(
        &self,
        url: &str,
        file: &ModelManifestFile,
        progress: &dyn Fn(u64, u64),
    ) -> Result<Vec<u8>, InstallError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            let bytes = fixture(url)?;
            return read_with_cancel(
                bytes.as_slice(),
                file.size,
                MAX_MODEL_FILE_BYTES,
                progress,
                &self.cancel,
            );
        }
        let response = self
            .file_client
            .get(url)
            .send()
            .map_err(|error| InstallError::DownloadFailed(error.to_string()))?;
        if !response.status().is_success() {
            return Err(InstallError::DownloadFailed(format!(
                "{} 下载失败：HTTP {}",
                file.name,
                response.status().as_u16()
            )));
        }
        read_with_cancel(
            response,
            file.size,
            MAX_MODEL_FILE_BYTES,
            progress,
            &self.cancel,
        )
    }
}

/// 把清单条目映射为下载地址后交给 `HttpFetcher`（`install_engine_models` 的端口适配）。
struct UrlFetcher<'a> {
    http: &'a HttpFetcher,
    manifest: &'a ModelManifest,
    total: u64,
}

impl ModelArtifactFetcher for UrlFetcher<'_> {
    fn check_cancelled(&self) -> Result<(), InstallError> {
        check_cancelled(&self.http.cancel)
    }

    fn fetch_file(&self, file: &ModelManifestFile) -> Result<Vec<u8>, InstallError> {
        // install_with_cache 按清单顺序逐个下载，前序文件已完成长度与哈希校验。
        let offset: u64 = self
            .manifest
            .files
            .iter()
            .take_while(|entry| entry.relative_path != file.relative_path)
            .map(|entry| entry.size)
            .sum();
        let url = file_download_url(&self.manifest.base_url, &file.relative_path);
        self.http.download_file(&url, file, &|read, _| {
            (self.http.on_progress)(offset + read, self.total)
        })
    }
}

/// 安装单个 OCR 模式的模型：逐源取清单 → staging 下载校验 → 提交权重与清单。
///
/// 安装根就是 `ocr_root`，清单的 `relative_path` 已带 `paddle/{mode}/` 前缀。
pub fn install_paddle_models(
    ocr_root: &Path,
    mode: OcrMode,
    sources: &[String],
    fetch_manifest: ManifestFetcher<'_>,
    http: &HttpFetcher,
) -> Result<InstalledModel, InstallError> {
    let manifest = fetch_manifest_from_sources(sources, &|url| {
        check_cancelled(&http.cancel)?;
        let result = fetch_manifest(url);
        check_cancelled(&http.cancel)?;
        let manifest = result?;
        ensure_manifest_matches_mode(&manifest, mode)?;
        validate_model_manifest(&manifest, PADDLE_TARGET)?;
        Ok(manifest)
    })?;
    let total = manifest
        .files
        .iter()
        .try_fold(0_u64, |sum, entry| sum.checked_add(entry.size))
        .ok_or_else(|| InstallError::DownloadFailed("清单总大小超限".into()))?;
    let fetcher = UrlFetcher {
        http,
        manifest: &manifest,
        total,
    };
    let content = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| InstallError::Io(error.to_string()))?;
    install_with_cache(
        ocr_root,
        PADDLE_TARGET,
        &manifest,
        &fetcher,
        Some((manifest_cache_path(ocr_root, mode)?, content)),
    )
}

/// 逐个清单源尝试，全部失败时汇总每个源的错误。
fn fetch_manifest_from_sources(
    sources: &[String],
    fetch_manifest: ManifestFetcher<'_>,
) -> Result<ModelManifest, InstallError> {
    if sources.is_empty() {
        return Err(InstallError::DownloadFailed(
            "没有可用的模型清单源".to_string(),
        ));
    }
    let mut errors = Vec::with_capacity(sources.len());
    for url in sources {
        match fetch_manifest(url) {
            Ok(manifest) => return Ok(manifest),
            Err(InstallError::Cancelled) => return Err(InstallError::Cancelled),
            Err(error) => errors.push(format!("{url}：{error}")),
        }
    }
    Err(InstallError::DownloadFailed(format!(
        "无法获取模型清单：{}",
        errors.join("；")
    )))
}

/// 拒绝与请求模式不符的清单：`paddle/fast/manifest.json` 不能描述 best 的文件。
fn ensure_manifest_matches_mode(
    manifest: &ModelManifest,
    mode: OcrMode,
) -> Result<(), InstallError> {
    let mode_prefix = format!("{PADDLE_MODEL_DIR}/{}/", mode.as_db_str());
    // 线上清单转换时已验证角色。缓存兼容统一标注为 model 的条目，按实际文件名和相对路径识别。
    if manifest.files.len() == PADDLE_LAYOUT.len()
        && PADDLE_LAYOUT.iter().all(|&(_, name)| {
            manifest.files.iter().any(|file| {
                file.name == name && file.relative_path.strip_prefix(&mode_prefix) == Some(name)
            })
        })
    {
        return Ok(());
    }
    Err(InstallError::DownloadFailed(format!(
        "清单文件不属于 {} 模式",
        mode.as_db_str()
    )))
}

/// 删除单个 OCR 模式的模型目录（含清单缓存）；目录不存在视为已删除。
pub fn remove_paddle_models(ocr_root: &Path, mode: OcrMode) -> Result<(), InstallError> {
    let mode_dir = mode_dir(ocr_root, mode)?;
    if !mode_dir.is_dir() {
        return Ok(());
    }
    fs::remove_dir_all(&mode_dir).map_err(|error| InstallError::Io(error.to_string()))
}

/// 查询单个 OCR 模式的安装状态：以缓存清单为准，逐文件比对大小与 SHA-256。
pub fn paddle_model_status(ocr_root: &Path, mode: OcrMode) -> OcrModelStatus {
    let Some(manifest) = read_manifest_cache(ocr_root, mode) else {
        return OcrModelStatus {
            mode,
            installed: false,
            engine_version: None,
            downloaded_bytes: 0,
            total_bytes: 0,
            missing_files: Vec::new(),
        };
    };

    let mut downloaded_bytes = 0_u64;
    let mut total_bytes = 0_u64;
    let mut missing_files = Vec::new();
    for file in &manifest.files {
        total_bytes = total_bytes.saturating_add(file.size);
        if model_file_intact(ocr_root, file) {
            downloaded_bytes = downloaded_bytes.saturating_add(file.size);
        } else {
            missing_files.push(file.name.clone());
        }
    }

    OcrModelStatus {
        mode,
        installed: !manifest.files.is_empty() && missing_files.is_empty(),
        engine_version: Some(manifest.version),
        downloaded_bytes,
        total_bytes,
        missing_files,
    }
}

/// `ocr_root/paddle/{mode}/` 目录，复用引擎布局常量，不创建目录。
fn mode_dir(ocr_root: &Path, mode: OcrMode) -> Result<PathBuf, InstallError> {
    let paths = paddle_model_paths_under(ocr_root, mode)?;
    paths
        .det
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| InstallError::UnsafePath(paths.det.display().to_string()))
}

fn manifest_cache_path(ocr_root: &Path, mode: OcrMode) -> Result<PathBuf, InstallError> {
    Ok(mode_dir(ocr_root, mode)?.join(MANIFEST_CACHE_FILE))
}

/// 读取缓存清单；缺失、损坏或引擎标识不是当前引擎时视为无缓存。
fn read_manifest_cache(ocr_root: &Path, mode: OcrMode) -> Option<ModelManifest> {
    let path = manifest_cache_path(ocr_root, mode).ok()?;
    let content = fs::read_to_string(path).ok()?;
    let manifest: ModelManifest = serde_json::from_str(&content).ok()?;
    if manifest.engine != PADDLE_ENGINE_ID
        || ensure_manifest_matches_mode(&manifest, mode).is_err()
        || validate_model_manifest(&manifest, PADDLE_TARGET).is_err()
    {
        return None;
    }
    Some(manifest)
}

/// 缓存清单中的文件是否完好：路径在 `ocr_root` 内、是普通文件、大小与 SHA-256 均匹配。
fn model_file_intact(ocr_root: &Path, file: &ModelManifestFile) -> bool {
    if validate_relative_path(&file.relative_path).is_err() {
        return false;
    }
    let Ok(target) = ensure_target_within_root(ocr_root, &ocr_root.join(&file.relative_path))
    else {
        return false;
    };
    let Ok(metadata) = fs::metadata(&target) else {
        return false;
    };
    metadata.is_file() && metadata.len() == file.size && file_sha256_matches(&target, &file.sha256)
}

/// 流式比对文件 SHA-256（模型文件最大约 21 MB，不整体读入内存）。
fn file_sha256_matches(path: &Path, expected_sha256: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    let digest = hasher.finalize();
    digest_hex(digest.as_slice()).eq_ignore_ascii_case(expected_sha256.trim())
}

/// 摘要字节转小写十六进制（`sha256_hex` 是对入参再哈希，不能当编码器用）。
fn digest_hex(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn base_url_with_slash(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    format!("{trimmed}/")
}

fn push_unique(urls: &mut Vec<String>, url: String) {
    if !urls.iter().any(|existing| existing == &url) {
        urls.push(url);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::Cursor;

    use tempfile::tempdir;

    use super::*;
    use crate::installer::manifest::validate_model_manifest;
    use crate::installer::sha256_hex;

    const BASE_URL: &str = "https://example.invalid/ocr/";
    const PUBLISHED_JSON: &str = r#"{"engine":{"id":"paddle","version":"2.0.0","platform":"windows-x64","mode":"fast","baseUrl":"https://huangsheng6668.github.io/iPaste/ocr/","files":[{"role":"det-model","name":"det.mnn","path":"paddle/fast/det.mnn","size":2439100,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},{"role":"rec-model","name":"rec.mnn","path":"paddle/fast/rec.mnn","size":8371960,"sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},{"role":"charset","name":"ppocr_keys_v5.txt","path":"paddle/fast/ppocr_keys_v5.txt","size":74008,"sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}]}}"#;

    type Fixture = HashMap<String, Result<Vec<u8>, InstallError>>;

    fn published_file(role: &str, name: &str, mode: &str, bytes: &[u8]) -> PublishedFile {
        PublishedFile {
            role: role.to_string(),
            name: name.to_string(),
            path: format!("paddle/{mode}/{name}"),
            size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            url: None,
            archive: None,
        }
    }

    fn published_manifest(mode: &str, det: &[u8], rec: &[u8], charset: &[u8]) -> PublishedManifest {
        PublishedManifest {
            engine: PublishedEngine {
                id: PADDLE_ENGINE_ID.to_string(),
                version: "2.0.0".to_string(),
                platform: PADDLE_PUBLISHED_PLATFORM.to_string(),
                mode: Some(mode.to_string()),
                base_url: BASE_URL.to_string(),
                files: vec![
                    published_file("det-model", "det.mnn", mode, det),
                    published_file("rec-model", "rec.mnn", mode, rec),
                    published_file("charset", PADDLE_CHARSET_FILE, mode, charset),
                ],
            },
        }
    }

    fn fixture_urls(mode: &str, det: &[u8], rec: &[u8], charset: &[u8]) -> Fixture {
        let mut files = HashMap::new();
        files.insert(
            file_download_url(BASE_URL, &format!("paddle/{mode}/det.mnn")),
            Ok(det.to_vec()),
        );
        files.insert(
            file_download_url(BASE_URL, &format!("paddle/{mode}/rec.mnn")),
            Ok(rec.to_vec()),
        );
        files.insert(
            file_download_url(BASE_URL, &format!("paddle/{mode}/{PADDLE_CHARSET_FILE}")),
            Ok(charset.to_vec()),
        );
        files
    }

    /// 不联网的下载器：以 URL → 字节的夹具替代 HTTPS。
    fn fixture_http(files: Fixture) -> HttpFetcher {
        let on_progress: Arc<dyn Fn(u64, u64) + Send + Sync> = Arc::new(|_, _| {});
        let mut fetcher =
            HttpFetcher::new(Duration::from_secs(1), Duration::from_secs(1), on_progress).unwrap();
        fetcher.fixture = Some(Arc::new(move |url: &str| {
            files
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(InstallError::DownloadFailed(format!("缺少夹具：{url}"))))
        }));
        fetcher
    }

    fn install_with_fixtures(ocr_root: &Path, mode: OcrMode) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mode_str = mode.as_db_str();
        let det = format!("det-{mode_str}").into_bytes();
        let rec = format!("rec-{mode_str}").into_bytes();
        let charset = format!("charset-{mode_str}").into_bytes();
        let manifest = published_manifest_to_model_manifest(
            &published_manifest(mode_str, &det, &rec, &charset),
            mode,
        )
        .unwrap();
        let http = fixture_http(fixture_urls(mode_str, &det, &rec, &charset));
        let sources = [manifest_url_for_base(BASE_URL, mode)];
        install_paddle_models(ocr_root, mode, &sources, &|_| Ok(manifest.clone()), &http).unwrap();
        (det, rec, charset)
    }

    #[test]
    fn manifest_sources_put_extras_first_and_dedup() {
        let extra = "https://mirror.example/ocr/".to_string();
        let sources = manifest_sources(std::slice::from_ref(&extra), OcrMode::Fast);
        assert_eq!(sources.len(), 2);
        assert!(sources[0].starts_with(&extra));
        assert!(sources[0].ends_with("ipaste-ocr-windows-x64-fast.json"));
        assert!(sources[1].starts_with(PADDLE_GITHUB_RELEASE_BASE_URL));
        assert!(sources[1].ends_with("ipaste-ocr-windows-x64-fast.json"));

        // 与兜底源相同的 extra、空 extra 都不重复计入
        let duplicated = manifest_sources(
            &[PADDLE_GITHUB_RELEASE_BASE_URL.to_string(), "  ".to_string()],
            OcrMode::Fast,
        );
        assert_eq!(duplicated.len(), 1);
        assert_eq!(
            duplicated[0],
            format!("{PADDLE_GITHUB_RELEASE_BASE_URL}ipaste-ocr-windows-x64-best.json")
                .replace("best", "fast")
        );
        assert_eq!(manifest_sources(&[], OcrMode::Best).len(), 1);
        assert!(
            manifest_sources(&[], OcrMode::Best)[0].ends_with("ipaste-ocr-windows-x64-best.json")
        );
    }

    #[test]
    fn published_manifest_converts_and_validates() {
        let det = b"det-bytes";
        let rec = b"rec-bytes";
        let charset = b"charset-bytes";
        let manifest = published_manifest_to_model_manifest(
            &published_manifest("fast", det, rec, charset),
            OcrMode::Fast,
        )
        .unwrap();

        // 线上 path 原样保留：安装根即 ocr_root，落点正好是引擎期望的布局
        let relative_paths: Vec<&str> = manifest
            .files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();
        assert_eq!(
            relative_paths,
            [
                "paddle/fast/det.mnn",
                "paddle/fast/rec.mnn",
                "paddle/fast/ppocr_keys_v5.txt"
            ]
        );
        assert_eq!(manifest.engine, PADDLE_ENGINE_ID);
        assert_eq!(manifest.target, PADDLE_TARGET);
        assert_eq!(manifest.base_url, BASE_URL);
        assert!(manifest.files.iter().all(|file| file.archive.is_none()));
        assert_eq!(
            manifest.files.iter().map(|file| file.size).sum::<u64>(),
            (det.len() + rec.len() + charset.len()) as u64
        );
        validate_model_manifest(&manifest, PADDLE_TARGET).unwrap();

        // 真实线上清单（无 url/archive 字段）也能解析并转换
        let parsed: PublishedManifest = serde_json::from_str(PUBLISHED_JSON).unwrap();
        let converted = published_manifest_to_model_manifest(&parsed, OcrMode::Fast).unwrap();
        assert_eq!(converted.version, "2.0.0");
        assert_eq!(converted.files.len(), 3);
        assert_eq!(converted.files[1].size, 8_371_960);
        assert_eq!(converted.files[2].name, PADDLE_CHARSET_FILE);
        assert_eq!(
            converted.base_url,
            "https://huangsheng6668.github.io/iPaste/ocr/"
        );
        assert_eq!(
            file_download_url(&converted.base_url, &converted.files[0].relative_path),
            "https://huangsheng6668.github.io/iPaste/ocr/paddle/fast/det.mnn"
        );
    }

    #[test]
    fn published_manifest_rejects_wrong_engine_mode_platform_http_and_archive() {
        let det = b"det-bytes";
        let rec = b"rec-bytes";
        let charset = b"charset-bytes";

        // 1) 引擎不受支持
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.id = "tesseract".to_string();
        assert!(matches!(
            published_manifest_to_model_manifest(&published, OcrMode::Fast),
            Err(InstallError::DownloadFailed(_))
        ));

        // 2) 模式不匹配
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.mode = Some("best".to_string());
        assert!(matches!(
            published_manifest_to_model_manifest(&published, OcrMode::Fast),
            Err(InstallError::DownloadFailed(_))
        ));

        // 3) 平台不匹配（原生拼写也不是线上清单的写法）
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.platform = "macos-aarch64".to_string();
        assert!(matches!(
            published_manifest_to_model_manifest(&published, OcrMode::Fast),
            Err(InstallError::UnknownTarget(platform)) if platform == "macos-aarch64"
        ));

        // 4) 下载地址非 HTTPS
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.base_url = "http://example.invalid/ocr/".to_string();
        assert!(matches!(
            published_manifest_to_model_manifest(&published, OcrMode::Fast),
            Err(InstallError::InsecureUrl)
        ));

        // 5) 模型文件使用压缩包
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[1].archive = Some("zip".to_string());
        assert!(matches!(
            published_manifest_to_model_manifest(&published, OcrMode::Fast),
            Err(InstallError::ArchiveDisallowed(name)) if name == "rec.mnn"
        ));
    }

    #[test]
    fn published_manifest_rejects_unexpected_file_layout() {
        let det = b"det-bytes";
        let rec = b"rec-bytes";
        let charset = b"charset-bytes";
        let convert = |published: &PublishedManifest| {
            published_manifest_to_model_manifest(published, OcrMode::Fast)
        };

        // 缺少 charset
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files.pop();
        assert!(matches!(
            convert(&published),
            Err(InstallError::DownloadFailed(_))
        ));

        // 多出一个未知角色
        let mut published = published_manifest("fast", det, rec, charset);
        published
            .engine
            .files
            .push(published_file("engine", "extra.bin", "fast", b"extra"));
        assert!(matches!(
            convert(&published),
            Err(InstallError::DownloadFailed(_))
        ));

        // 角色重复
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[2] = published_file("det-model", "det2.mnn", "fast", charset);
        assert!(matches!(
            convert(&published),
            Err(InstallError::DownloadFailed(_))
        ));

        // 文件名与角色不对应
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[2].name = "other_keys.txt".to_string();
        published.engine.files[2].path = "paddle/fast/other_keys.txt".to_string();
        assert!(matches!(
            convert(&published),
            Err(InstallError::DownloadFailed(_))
        ));

        // 路径不在期望的模式目录下
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[0].path = "paddle/best/det.mnn".to_string();
        assert!(matches!(
            convert(&published),
            Err(InstallError::DownloadFailed(_))
        ));

        // 文件名含路径分隔符 / 父目录引用
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[0].name = "../det.mnn".to_string();
        assert!(
            matches!(convert(&published), Err(InstallError::UnsafePath(name)) if name == "../det.mnn")
        );

        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[0].path = "../det.mnn".to_string();
        assert!(matches!(
            convert(&published),
            Err(InstallError::UnsafePath(_))
        ));

        // 清单为空
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files.clear();
        assert!(matches!(
            convert(&published),
            Err(InstallError::EmptyManifest)
        ));

        // size / sha256 交给原生清单校验兜底
        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[0].size = 0;
        assert!(matches!(
            convert(&published),
            Err(InstallError::SizeMismatch { .. })
        ));

        let mut published = published_manifest("fast", det, rec, charset);
        published.engine.files[0].sha256 = "zz".to_string();
        assert!(matches!(
            convert(&published),
            Err(InstallError::Sha256Mismatch(_))
        ));
    }

    #[test]
    fn read_limited_enforces_size_and_reports_progress() {
        let payload = vec![7_u8; 200_000];
        let expected = payload.len() as u64;

        // 正常读取：按 64 KiB 分块上报进度，末次上报等于声明大小
        let progress = RefCell::new(Vec::new());
        let bytes = read_limited(
            Cursor::new(payload.clone()),
            expected,
            1_000_000,
            &|done, total| progress.borrow_mut().push((done, total)),
        )
        .unwrap();
        assert_eq!(bytes, payload);
        let progress = progress.into_inner();
        assert_eq!(progress.len(), 4);
        assert_eq!(progress[0], (65_536, expected));
        assert_eq!(progress.last(), Some(&(expected, expected)));
        assert!(progress.iter().all(|(_, total)| *total == expected));
        assert!(progress.windows(2).all(|pair| pair[0].0 < pair[1].0));

        // 短读：实际字节数少于清单声明
        let err = read_limited(
            Cursor::new(payload.clone()),
            expected + 1,
            1_000_000,
            &|_, _| {},
        )
        .unwrap_err();
        assert!(matches!(
            err,
            InstallError::SizeMismatch { expected, actual } if expected == 200_001 && actual == 200_000
        ));

        let mut oversized = Cursor::new(&payload);
        let err =
            read_limited(&mut oversized, 3, 1_000_000, &|_, _| panic!("oversized")).unwrap_err();
        assert!(matches!(
            err,
            InstallError::SizeMismatch {
                expected: 3,
                actual: 4
            }
        ));
        assert_eq!(oversized.position(), 4);

        // 声明大小超出单文件上限
        let err = read_limited(Cursor::new(payload), expected, 100_000, &|_, _| {}).unwrap_err();
        assert!(matches!(err, InstallError::DownloadFailed(_)));

        // 声明大小本身超过上限：不读直接拒绝
        let err =
            read_limited(Cursor::new(vec![0_u8; 16]), 100_001, 100_000, &|_, _| {}).unwrap_err();
        assert!(matches!(err, InstallError::DownloadFailed(_)));

        // 长度未知（0）时只受上限约束
        let bytes = read_limited(
            Cursor::new(b"unknown-length".to_vec()),
            0,
            1_000,
            &|_, _| {},
        )
        .unwrap();
        assert_eq!(bytes, b"unknown-length");
    }

    #[test]
    fn install_progress_covers_all_files_and_skips_wrong_mode_source() {
        let tmp = tempdir().unwrap();
        let mode = OcrMode::Fast;
        let fast = published_manifest_to_model_manifest(
            &published_manifest("fast", b"12", b"345", b"6"),
            mode,
        )
        .unwrap();
        let best = published_manifest_to_model_manifest(
            &published_manifest("best", b"a", b"b", b"c"),
            OcrMode::Best,
        )
        .unwrap();
        let mut http = fixture_http(fixture_urls("fast", b"12", b"345", b"6"));
        let progress = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = progress.clone();
        http.on_progress = Arc::new(move |read, total| seen.lock().unwrap().push((read, total)));
        install_paddle_models(
            tmp.path(),
            mode,
            &["wrong".into(), "valid".into()],
            &|url| {
                Ok(if url == "wrong" {
                    best.clone()
                } else {
                    fast.clone()
                })
            },
            &http,
        )
        .unwrap();
        assert_eq!(*progress.lock().unwrap(), vec![(2, 6), (5, 6), (6, 6)]);
        assert!(paddle_model_status(tmp.path(), mode).installed);
    }

    #[test]
    fn install_tries_sources_in_order() {
        let tmp = tempdir().unwrap();
        let ocr_root = tmp.path();
        let det = b"det-bytes";
        let rec = b"rec-bytes";
        let charset = b"charset-bytes";
        let good = published_manifest_to_model_manifest(
            &published_manifest("fast", det, rec, charset),
            OcrMode::Fast,
        )
        .unwrap();
        let first = "https://first.invalid/ipaste-ocr-windows-x64-fast.json".to_string();
        let second = "https://second.invalid/ipaste-ocr-windows-x64-fast.json".to_string();

        let requested = RefCell::new(Vec::new());
        let fetch = |url: &str| {
            requested.borrow_mut().push(url.to_string());
            if url == second {
                Ok(good.clone())
            } else {
                Err(InstallError::DownloadFailed("HTTP 404".to_string()))
            }
        };
        let http = fixture_http(fixture_urls("fast", det, rec, charset));

        let installed = install_paddle_models(
            ocr_root,
            OcrMode::Fast,
            &[first.clone(), second.clone()],
            &fetch,
            &http,
        )
        .unwrap();

        // 第一个源失败后按顺序尝试第二个源，版本取自第二个清单
        assert_eq!(*requested.borrow(), vec![first.clone(), second.clone()]);
        assert_eq!(installed.version, "2.0.0");
        assert_eq!(installed.engine, PADDLE_ENGINE_ID);
        assert_eq!(installed.target, PADDLE_TARGET);

        // 文件落在引擎期望的位置，清单缓存已写入
        let paths = paddle_model_paths_under(ocr_root, OcrMode::Fast).unwrap();
        assert_eq!(fs::read(&paths.det).unwrap(), det);
        assert_eq!(fs::read(&paths.rec).unwrap(), rec);
        assert_eq!(fs::read(&paths.charset).unwrap(), charset);
        assert!(manifest_cache_path(ocr_root, OcrMode::Fast)
            .unwrap()
            .is_file());
        let status = paddle_model_status(ocr_root, OcrMode::Fast);
        assert!(status.installed);
        assert_eq!(status.engine_version.as_deref(), Some("2.0.0"));

        // 全部源都失败 → 报错且不写缓存
        let empty_root = tmp.path().join("empty");
        let err = install_paddle_models(
            &empty_root,
            OcrMode::Fast,
            std::slice::from_ref(&first),
            &fetch,
            &http,
        )
        .unwrap_err();
        assert!(matches!(err, InstallError::DownloadFailed(_)));
        assert!(!empty_root.exists());

        // 源列表为空同样报错
        let err =
            install_paddle_models(&empty_root, OcrMode::Fast, &[], &fetch, &http).unwrap_err();
        assert!(matches!(err, InstallError::DownloadFailed(_)));
    }

    #[test]
    fn cancel_during_read_stops_before_next_chunk() {
        let cancel = AtomicBool::new(false);
        let bytes = vec![7u8; 128 * 1024];
        let mut reader = Cursor::new(&bytes);
        let result = read_with_cancel(
            &mut reader,
            0,
            bytes.len() as u64,
            &|_, _| {
                cancel.store(true, Ordering::Release);
            },
            &cancel,
        );
        assert_eq!(result, Err(InstallError::Cancelled));
        assert_eq!(reader.position(), 64 * 1024);
    }

    #[test]
    fn cancel_stops_manifest_fallback_and_preserves_installed_model() {
        let tmp = tempdir().unwrap();
        let mode = OcrMode::Fast;
        install_with_fixtures(tmp.path(), mode);
        let old = paddle_model_status(tmp.path(), mode);
        let sources = ["first".to_owned(), "second".to_owned()];
        let cancel = Arc::new(AtomicBool::new(false));
        let http = fixture_http(HashMap::new()).with_cancel(cancel.clone());
        let result = install_paddle_models(
            tmp.path(),
            mode,
            &sources,
            &|url| {
                assert_eq!(url, "first");
                cancel.store(true, Ordering::Release);
                Err(InstallError::DownloadFailed("interrupted".into()))
            },
            &http,
        );
        assert_eq!(result, Err(InstallError::Cancelled));
        assert_eq!(paddle_model_status(tmp.path(), mode), old);
    }

    #[test]
    fn cancellation_after_last_file_preserves_weights_and_manifest() {
        let tmp = tempdir().unwrap();
        let mode = OcrMode::Fast;
        install_with_fixtures(tmp.path(), mode);
        let old = paddle_model_status(tmp.path(), mode);
        let manifest = published_manifest_to_model_manifest(
            &published_manifest("fast", b"d", b"r", b"c"),
            mode,
        )
        .unwrap();
        let files = fixture_urls("fast", b"d", b"r", b"c");
        let cancel = Arc::new(AtomicBool::new(false));
        let mut http = fixture_http(HashMap::new()).with_cancel(cancel.clone());
        let last = manifest.files.last().unwrap().relative_path.clone();
        http.fixture = Some(Arc::new(move |url| {
            if url.ends_with(&last) {
                cancel.store(true, Ordering::Release);
            }
            files[url].clone()
        }));
        let result = install_paddle_models(
            tmp.path(),
            mode,
            &["first".into()],
            &|_| Ok(manifest.clone()),
            &http,
        );
        assert_eq!(result, Err(InstallError::Cancelled));
        assert!(old.installed);
        assert_eq!(paddle_model_status(tmp.path(), mode), old);
        assert!(fs::read_dir(tmp.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".staging-")));
    }

    #[test]
    fn cache_replacement_failure_rolls_back_model_files() {
        let tmp = tempdir().unwrap();
        let mode = OcrMode::Fast;
        let (det, rec, charset) = install_with_fixtures(tmp.path(), mode);
        let cache = manifest_cache_path(tmp.path(), mode).unwrap();
        fs::remove_file(&cache).unwrap();
        fs::create_dir(&cache).unwrap();
        let manifest = published_manifest_to_model_manifest(
            &published_manifest("fast", b"d", b"r", b"c"),
            mode,
        )
        .unwrap();
        let http = fixture_http(fixture_urls("fast", b"d", b"r", b"c"));
        let result = install_paddle_models(
            tmp.path(),
            mode,
            &["first".into()],
            &|_| Ok(manifest.clone()),
            &http,
        );
        assert!(matches!(result, Err(InstallError::Io(_))));
        let paths = paddle_model_paths_under(tmp.path(), mode).unwrap();
        assert_eq!(fs::read(paths.det).unwrap(), det);
        assert_eq!(fs::read(paths.rec).unwrap(), rec);
        assert_eq!(fs::read(paths.charset).unwrap(), charset);
        assert!(cache.is_dir());
    }

    #[test]
    fn failed_download_leaves_previous_models_intact() {
        let tmp = tempdir().unwrap();
        let ocr_root = tmp.path();
        let old_bytes = b"previous-working-model";
        let paths = paddle_model_paths_under(ocr_root, OcrMode::Fast).unwrap();
        fs::create_dir_all(paths.det.parent().unwrap()).unwrap();
        fs::write(&paths.det, old_bytes).unwrap();

        let det = b"new-det-bytes";
        let rec = b"new-rec-bytes";
        let charset = b"new-charset-bytes";
        let manifest = published_manifest_to_model_manifest(
            &published_manifest("fast", det, rec, charset),
            OcrMode::Fast,
        )
        .unwrap();
        let mut files = fixture_urls("fast", det, rec, charset);
        files.insert(
            file_download_url(BASE_URL, "paddle/fast/rec.mnn"),
            Err(InstallError::DownloadFailed(
                "network interrupted".to_string(),
            )),
        );
        let http = fixture_http(files);
        let sources = [manifest_url_for_base(BASE_URL, OcrMode::Fast)];

        let err = install_paddle_models(
            ocr_root,
            OcrMode::Fast,
            &sources,
            &|_| Ok(manifest.clone()),
            &http,
        )
        .unwrap_err();
        assert!(matches!(err, InstallError::DownloadFailed(_)));

        // 已装模型内容不变，staging 已清理，失败不落清单缓存
        assert_eq!(fs::read(&paths.det).unwrap(), old_bytes);
        assert!(fs::read_dir(ocr_root).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".staging-")));
        assert!(!manifest_cache_path(ocr_root, OcrMode::Fast)
            .unwrap()
            .exists());
        assert!(!paddle_model_status(ocr_root, OcrMode::Fast).installed);
    }

    #[test]
    fn install_rejects_manifest_of_another_mode() {
        let tmp = tempdir().unwrap();
        let ocr_root = tmp.path();
        let det = b"det-bytes";
        let rec = b"rec-bytes";
        let charset = b"charset-bytes";
        // best 的清单混进 fast 的安装请求：必须拒绝，否则 fast 的缓存会描述 best 的文件
        let manifest = published_manifest_to_model_manifest(
            &published_manifest("best", det, rec, charset),
            OcrMode::Best,
        )
        .unwrap();
        let http = fixture_http(fixture_urls("best", det, rec, charset));
        let sources = [manifest_url_for_base(BASE_URL, OcrMode::Best)];
        let err = install_paddle_models(
            ocr_root,
            OcrMode::Fast,
            &sources,
            &|_| Ok(manifest.clone()),
            &http,
        )
        .unwrap_err();
        assert!(matches!(err, InstallError::DownloadFailed(_)));
        assert!(!ocr_root.join(PADDLE_MODEL_DIR).exists());
    }

    #[test]
    fn incomplete_or_cross_mode_cache_does_not_report_installed() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        install_with_fixtures(root, OcrMode::Fast);
        install_with_fixtures(root, OcrMode::Best);
        let path = manifest_cache_path(root, OcrMode::Fast).unwrap();
        let mut manifest = read_manifest_cache(root, OcrMode::Fast).unwrap();
        manifest.files.pop();
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(!paddle_model_status(root, OcrMode::Fast).installed);

        fs::copy(manifest_cache_path(root, OcrMode::Best).unwrap(), path).unwrap();
        assert!(!paddle_model_status(root, OcrMode::Fast).installed);
        assert!(paddle_model_status(root, OcrMode::Best).installed);
    }

    #[test]
    fn paddle_model_status_reports_missing_files() {
        let tmp = tempdir().unwrap();
        let ocr_root = tmp.path();

        // 无缓存清单：全部归零，不臆造缺失文件
        let status = paddle_model_status(ocr_root, OcrMode::Fast);
        assert_eq!(
            status,
            OcrModelStatus {
                mode: OcrMode::Fast,
                installed: false,
                engine_version: None,
                downloaded_bytes: 0,
                total_bytes: 0,
                missing_files: Vec::new(),
            }
        );

        let (det, rec, charset) = install_with_fixtures(ocr_root, OcrMode::Fast);
        let paths = paddle_model_paths_under(ocr_root, OcrMode::Fast).unwrap();
        fs::remove_file(&paths.rec).unwrap();
        fs::remove_file(&paths.charset).unwrap();

        let status = paddle_model_status(ocr_root, OcrMode::Fast);
        assert!(!status.installed);
        assert_eq!(
            status.missing_files,
            vec!["rec.mnn".to_string(), PADDLE_CHARSET_FILE.to_string()]
        );
        assert_eq!(status.engine_version.as_deref(), Some("2.0.0"));
        assert_eq!(
            status.total_bytes,
            (det.len() + rec.len() + charset.len()) as u64
        );
        assert_eq!(status.downloaded_bytes, det.len() as u64);
        assert_eq!(status.mode, OcrMode::Fast);

        // 另一个模式互不影响
        assert!(!paddle_model_status(ocr_root, OcrMode::Best).installed);
    }

    #[test]
    fn corrupt_model_is_reported_missing() {
        let tmp = tempdir().unwrap();
        let ocr_root = tmp.path();
        let (det, rec, charset) = install_with_fixtures(ocr_root, OcrMode::Fast);
        let paths = paddle_model_paths_under(ocr_root, OcrMode::Fast).unwrap();

        // 大小正确但内容被改：SHA-256 不匹配
        fs::write(&paths.det, vec![b'X'; det.len()]).unwrap();
        let status = paddle_model_status(ocr_root, OcrMode::Fast);
        assert!(!status.installed);
        assert!(status.missing_files.contains(&"det.mnn".to_string()));
        assert_eq!(status.downloaded_bytes, (rec.len() + charset.len()) as u64);

        // 大小不符同样算缺失（缺失列表保持清单顺序）
        fs::write(&paths.rec, b"short").unwrap();
        let status = paddle_model_status(ocr_root, OcrMode::Fast);
        assert_eq!(
            status.missing_files,
            vec!["det.mnn".to_string(), "rec.mnn".to_string()]
        );
        assert_eq!(status.downloaded_bytes, charset.len() as u64);
    }

    #[test]
    fn remove_paddle_models_deletes_only_that_mode() {
        let tmp = tempdir().unwrap();
        let ocr_root = tmp.path();
        install_with_fixtures(ocr_root, OcrMode::Fast);
        let (det, rec, charset) = install_with_fixtures(ocr_root, OcrMode::Best);

        remove_paddle_models(ocr_root, OcrMode::Fast).unwrap();
        assert!(!ocr_root.join(PADDLE_MODEL_DIR).join("fast").exists());

        // best 的模型与清单缓存原样保留
        let best = paddle_model_paths_under(ocr_root, OcrMode::Best).unwrap();
        assert_eq!(fs::read(&best.det).unwrap(), det);
        assert_eq!(fs::read(&best.rec).unwrap(), rec);
        assert_eq!(fs::read(&best.charset).unwrap(), charset);
        assert!(manifest_cache_path(ocr_root, OcrMode::Best)
            .unwrap()
            .is_file());
        assert!(paddle_model_status(ocr_root, OcrMode::Best).installed);
        assert_eq!(
            paddle_model_status(ocr_root, OcrMode::Fast),
            OcrModelStatus {
                mode: OcrMode::Fast,
                installed: false,
                engine_version: None,
                downloaded_bytes: 0,
                total_bytes: 0,
                missing_files: Vec::new(),
            }
        );

        // 幂等：目录不存在时仍为 Ok
        remove_paddle_models(ocr_root, OcrMode::Fast).unwrap();
        remove_paddle_models(&tmp.path().join("never-installed"), OcrMode::Fast).unwrap();
    }

    #[test]
    fn fetch_manifest_rejects_non_https_url() {
        let on_progress: Arc<dyn Fn(u64, u64) + Send + Sync> = Arc::new(|_, _| {});
        let http =
            HttpFetcher::new(Duration::from_secs(1), Duration::from_secs(1), on_progress).unwrap();
        let err = http
            .fetch_manifest(
                "http://example.invalid/ocr/ipaste-ocr-windows-x64-fast.json",
                OcrMode::Fast,
            )
            .unwrap_err();
        assert!(matches!(err, InstallError::InsecureUrl));
    }
}
