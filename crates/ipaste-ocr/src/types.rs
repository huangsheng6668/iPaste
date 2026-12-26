//! OCR 核心类型契约：引擎枚举、五种识别语言、受控图像源、世代结果与目标平台矩阵。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 支持的三类 OCR 引擎（本地引擎、Manga-OCR 独立 sidecar、显式 OpenAI 兼容云端点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrEngineId {
    Local,
    Manga,
    Openai,
}

impl OcrEngineId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Manga => "manga",
            Self::Openai => "openai",
        }
    }

    pub fn is_cloud(self) -> bool {
        matches!(self, Self::Openai)
    }
}

/// 保留现有五种 OCR 语言选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OcrLanguage {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "zh-Hans")]
    ZhHans,
    #[serde(rename = "zh-Hant")]
    ZhHant,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "ja")]
    Ja,
}

impl OcrLanguage {
    pub const ALL: [OcrLanguage; 5] = [
        OcrLanguage::Auto,
        OcrLanguage::ZhHans,
        OcrLanguage::ZhHant,
        OcrLanguage::En,
        OcrLanguage::Ja,
    ];

    pub fn as_code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ZhHans => "zh-Hans",
            Self::ZhHant => "zh-Hant",
            Self::En => "en",
            Self::Ja => "ja",
        }
    }

    pub fn from_code(raw: &str) -> Option<Self> {
        match raw.trim() {
            "auto" => Some(Self::Auto),
            "zh-Hans" => Some(Self::ZhHans),
            "zh-Hant" => Some(Self::ZhHant),
            "en" => Some(Self::En),
            "ja" => Some(Self::Ja),
            _ => None,
        }
    }
}

/// OCR 输入源：仅接受已规范化的受控目录路径或已校验的内存字节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrSource {
    ImagePath { canonical_path: PathBuf },
    OwnedImageBytes { bytes: Vec<u8>, mime: String },
}

impl OcrSource {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::ImagePath { canonical_path } => canonical_path.as_os_str().is_empty(),
            Self::OwnedImageBytes { bytes, .. } => bytes.is_empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrRequest {
    pub generation: u64,
    pub source: OcrSource,
    pub engine: OcrEngineId,
    pub language: OcrLanguage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrWord {
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub confidence: f64,
    pub line_index: i64,
    pub word_index: i64,
}

/// OCR 结构化错误：严禁在错误文案中回显图片字节、识别正文或 API Key。
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
pub enum OcrError {
    #[error("OCR 输入为空")]
    EmptySource,
    #[error("OCR 图片路径非法：{0}")]
    InvalidPath(String),
    #[error("OCR 图片路径越界")]
    PathEscape,
    #[error("OCR 图片文件不存在")]
    MissingFile,
    #[error("不支持的图片格式或文件头损坏")]
    InvalidImageFormat,
    #[error("本地 OCR 模型未安装，请先在设置中下载")]
    ModelNotInstalled,
    #[error("图片原始大小超过上限（{actual} > {limit} 字节）")]
    OversizedPayload { actual: usize, limit: usize },
    #[error("图片解码尺寸超过上限（{width}x{height}）")]
    ExcessiveDimensions { width: u32, height: u32 },
    #[error("缩放系数无效")]
    InvalidScale,
    #[error("OCR 任务已取消")]
    Cancelled,
    #[error("当前平台不支持该 OCR 引擎：{0}")]
    UnsupportedEngine(String),
    #[error("OCR 引擎执行失败：{0}")]
    EngineFailed(String),
    #[error("云 OCR 限流（HTTP 429）")]
    RateLimited,
    #[error("云 OCR 鉴权失败（HTTP {0}）")]
    AuthError(u16),
    #[error("云 OCR 请求失败：{0}")]
    NetworkError(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrResult {
    pub generation: u64,
    pub text: String,
    pub detected_languages: Vec<String>,
    pub engine_id: OcrEngineId,
    pub words: Vec<OcrWord>,
    pub error: Option<OcrError>,
}

/// 仅携带世代/任务 ID 与计数的进度事件，绝不携带原始图片字节或识别正文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrProgressEvent {
    pub operation_id: u64,
    pub generation: u64,
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// 目标平台 OCR 能力矩阵（保留现有约束：Intel Mac 仅本地 Vision，不宣称 mOCR ONNX 支持）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrTargetMatrix;

impl OcrTargetMatrix {
    pub fn supports_mocr_onnx(os: &str, arch: &str) -> bool {
        matches!((os, arch), ("windows", "x86_64") | ("macos", "aarch64"))
    }

    pub fn supports_local_vision(os: &str) -> bool {
        os == "macos"
    }

    pub fn supports_paddle(os: &str, arch: &str) -> bool {
        os == "windows" && arch == "x86_64"
    }

    pub fn mocr_sidecar_triple(os: &str, arch: &str) -> Option<&'static str> {
        match (os, arch) {
            ("windows", "x86_64") => Some("mocr_engine-x86_64-pc-windows-msvc.exe"),
            ("macos", "aarch64") => Some("mocr_engine-aarch64-apple-darwin"),
            _ => None,
        }
    }
}
