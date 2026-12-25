//! 核心领域数据模型（无 UI 指针、无 Tauri 句柄、无明文凭据 handle）。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CollectionKind {
    History,
    Category,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub enum PanelOpenBehavior {
    History,
    LastSelected,
}

impl PanelOpenBehavior {
    pub fn default_value() -> Self {
        Self::History
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "history" => Some(Self::History),
            "last_selected" => Some(Self::LastSelected),
            _ => None,
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::History => "history",
            Self::LastSelected => "last_selected",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub enum PanelLayout {
    Top,
    Side,
}

impl PanelLayout {
    pub fn default_value() -> Self {
        Self::Top
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "top" => Some(Self::Top),
            "side" => Some(Self::Side),
            _ => None,
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Side => "side",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub enum OcrMode {
    Fast,
    Best,
}

impl OcrMode {
    pub fn default_value() -> Self {
        Self::Fast
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "fast" => Some(Self::Fast),
            "best" => Some(Self::Best),
            _ => None,
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Best => "best",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub enum OcrEngine {
    Local,
    Manga,
    Openai,
}

impl OcrEngine {
    pub fn default_value() -> Self {
        Self::Local
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "local" => Some(Self::Local),
            "manga" => Some(Self::Manga),
            "openai" => Some(Self::Openai),
            _ => None,
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Manga => "manga",
            Self::Openai => "openai",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub enum Language {
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "ja")]
    Ja,
    #[serde(rename = "ko")]
    Ko,
    #[serde(rename = "de")]
    De,
    #[serde(rename = "fr")]
    Fr,
    #[serde(rename = "es")]
    Es,
}

impl Language {
    pub fn default_value() -> Self {
        Self::System
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "system" => Some(Self::System),
            "zh-CN" => Some(Self::ZhCn),
            "en" => Some(Self::En),
            "ja" => Some(Self::Ja),
            "ko" => Some(Self::Ko),
            "de" => Some(Self::De),
            "fr" => Some(Self::Fr),
            "es" => Some(Self::Es),
            _ => None,
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::ZhCn => "zh-CN",
            Self::En => "en",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct ClipItem {
    pub id: String,
    pub clip_type: String,
    pub content_hash: String,
    pub display_name: Option<String>,
    pub preview_text: String,
    pub text: String,
    pub source_app: Option<String>,
    pub last_captured_at: String,
    pub favorite_count: i64,
    pub is_pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct ClipPage {
    pub clips: Vec<ClipItem>,
    pub has_more: bool,
    pub total_count: usize,
    pub all_count: usize,
    pub text_count: usize,
    pub image_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct Category {
    pub id: String,
    pub name: String,
    pub color: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct CategoryItem {
    pub id: String,
    pub category_id: String,
    pub clip_snapshot_id: String,
    pub clip_type: String,
    pub content_hash: String,
    pub display_name: Option<String>,
    pub preview_text: String,
    pub text: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
    pub sync_state: String,
    pub is_pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct CategoryHitGroup {
    pub category: Category,
    pub items: Vec<CategoryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub enum SearchResult {
    History { page: ClipPage },
    CategoryHits { groups: Vec<CategoryHitGroup> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct CloudSettings {
    pub api_address: String,
    /// 面向 UI 始终为脱敏掩码或空串；明文永不通过公开 DTO 返回。
    pub api_key: String,
    pub enabled: bool,
    pub last_connected_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct CloudOcrPromptMessage {
    pub role: String,
    pub content: String,
}

pub fn default_openai_ocr_prompts() -> Vec<CloudOcrPromptMessage> {
    vec![
        CloudOcrPromptMessage {
            role: "system".to_string(),
            content: "You are an OCR engine.\nRecognition language: {recognition_language}\nExtract all readable visible text from the user's image. Return the recognized text only. Preserve line breaks and reading order. If no text is present, return an empty response. Do not describe the image or add explanations.".to_string(),
        },
        CloudOcrPromptMessage {
            role: "user".to_string(),
            content: "Recognize all text in this image. Recognition language: {recognition_language}.".to_string(),
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct OpenaiOcrProfile {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    /// 面向 UI 始终为脱敏掩码或空串。
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub has_api_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct CloudOcrSettings {
    pub openai_base_url: String,
    pub openai_model: String,
    /// 面向 UI 始终为脱敏掩码或空串。
    pub openai_api_key: String,
    pub openai_profiles: Vec<OpenaiOcrProfile>,
    pub active_openai_profile_id: String,
    pub custom_prompts: Vec<CloudOcrPromptMessage>,
    pub configured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub struct AppSettings {
    pub shortcut: String,
    pub ocr_shortcut: String,
    pub retention_days: i64,
    pub append_copy_timeout_minutes: i64,
    pub panel_open_behavior: PanelOpenBehavior,
    pub panel_layout: PanelLayout,
    pub ocr_mode: OcrMode,
    pub ocr_engine: OcrEngine,
    pub language: Language,
    pub cloud: CloudSettings,
    pub cloud_ocr: CloudOcrSettings,
}

/// 原生命令层使用的设置增量补丁（快捷键保留独立命令以便冲突回滚）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub retention_days: Option<i64>,
    pub append_copy_timeout_minutes: Option<i64>,
    pub panel_open_behavior: Option<PanelOpenBehavior>,
    pub panel_layout: Option<PanelLayout>,
    pub ocr_mode: Option<OcrMode>,
    pub ocr_engine: Option<OcrEngine>,
    pub language: Option<Language>,
}

/// 粘贴请求契约：core 负责去重标记/历史记录，platform 负责目标焦点恢复与投递。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PasteRequest {
    pub history_id: String,
    pub clip_type: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PasteResult {
    pub copied_to_clipboard: bool,
    pub pasted_to_target: bool,
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedClipboardItem {
    pub clip_type: String,
    pub content_hash: String,
    pub preview_text: String,
    pub text: String,
    pub image_bytes: Option<Vec<u8>>,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-rs", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-rs", ts(export))]
pub enum AutoSyncMode {
    Off,
    TextOnly,
    All,
}

impl AutoSyncMode {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::TextOnly => "text_only",
            Self::All => "all",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim() {
            "off" => Self::Off,
            "all" => Self::All,
            "text_only" => Self::TextOnly,
            // 读不懂的值一律按关闭处理：自动同步的范围宁可变小，不可变大。
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    pub node_id: String,
    pub device_name: String,
    pub relay_url: Option<String>,
    pub direct_addrs: Vec<String>,
    pub auto_sync_mode: AutoSyncMode,
    pub recv_auto_sync_mode: AutoSyncMode,
    pub added_at: String,
    pub last_seen_at: Option<String>,
    pub revoked_at: Option<String>,
}

/// 自动推送全局设置（settings KV `sync_auto_push_master` / `sync_auto_push_notify`；缺省 false/false）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AutoPushSettings {
    pub master: bool,
    pub notify: bool,
}

/// 设备在线状态（同步注册表的运行态，不入库）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeviceOnline {
    Offline,
    Connecting,
    Connected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub device: PairedDevice,
    pub online: DeviceOnline,
}

/// 追加复制进行中的状态。接收端据此决定收到的内容是否写入系统剪贴板：
/// 追加复制进行中只入库，不覆盖用户正在合并的内容。
#[derive(Debug, Clone, Default)]
pub struct AppendCopyState {
    pub is_enabled: bool,
    pub clip_id: Option<String>,
    pub session_id: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tombstone {
    pub entity: String,
    pub entity_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudPushPayload {
    pub categories: Vec<Category>,
    pub category_items: Vec<CategoryItem>,
    pub tombstones: Vec<Tombstone>,
}

/// 核心服务快照（供原生 GPUI 面板首屏与刷新用，settings 始终脱敏）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CoreSnapshot {
    pub page: ClipPage,
    pub categories: Vec<Category>,
    pub settings: AppSettings,
    pub theme_preference: Option<String>,
    pub ocr_language_preference: Option<String>,
}
