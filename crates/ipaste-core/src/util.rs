//! 无 Tauri / 无 OS 依赖的纯辅助函数与常量。

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{SecondsFormat, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const CLIP_PAGE_SIZE: usize = 20;
pub const DEFAULT_RETENTION_DAYS: i64 = 30;
pub const DEFAULT_APPEND_COPY_TIMEOUT_MINUTES: i64 = 15;
pub const DEFAULT_SHORTCUT: &str = "CommandOrControl+Shift+V";
pub const DEFAULT_OCR_SHORTCUT: &str = "CommandOrControl+Shift+O";
pub const RETENTION_OPTIONS: [i64; 4] = [7, 30, 90, 365];
pub const APPEND_COPY_TIMEOUT_OPTIONS: [i64; 5] = [5, 10, 15, 30, 60];
pub const MASKED_SECRET_SENTINEL: &str = "••••••••";
pub const DEFAULT_CLIPBOARD_SEEDS: [&str; 2] = [
    "欢迎使用 iPaste：快捷键唤起面板，搜索并一键回贴历史剪贴板。",
    "https://github.com/huangsheng6668/iPaste",
];

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub fn hash_text(text: &str) -> String {
    hash_bytes(text.as_bytes())
}

pub fn preview(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(180).collect()
}

pub fn is_color(text: &str) -> bool {
    let value = text.trim();
    if let Some(hex) = value.strip_prefix('#') {
        return (hex.len() == 3 || hex.len() == 6 || hex.len() == 8)
            && hex.chars().all(|char| char.is_ascii_hexdigit());
    }
    value.starts_with("rgb(") || value.starts_with("rgba(")
}

pub fn detect_clip_type(text: &str) -> String {
    let lower = text.trim().to_lowercase();
    if is_color(text) {
        "color".to_string()
    } else if lower.starts_with("http://") || lower.starts_with("https://") {
        "link".to_string()
    } else {
        "text".to_string()
    }
}

pub fn clean_clip_type_filter(value: &str) -> String {
    match value {
        "text" | "image" => value.to_string(),
        _ => "all".to_string(),
    }
}

pub fn clean_category_name(name: String) -> Result<String, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        Err("请输入分类名称".to_string())
    } else if name.chars().count() > 40 {
        Err("分类名称不能超过 40 个字符".to_string())
    } else {
        Ok(name)
    }
}

pub fn clean_display_name(name: Option<String>) -> Result<Option<String>, String> {
    let Some(name) = name else {
        return Ok(None);
    };
    let name = name.trim().to_string();
    if name.is_empty() {
        Ok(None)
    } else if name.chars().count() > 80 {
        Err("条目名称不能超过 80 个字符".to_string())
    } else {
        Ok(Some(name))
    }
}

pub const RETENTION_MIN_DAYS: i64 = 1;
pub const RETENTION_MAX_DAYS: i64 = 3650;
pub const APPEND_COPY_TIMEOUT_MIN_MINUTES: i64 = 1;
pub const APPEND_COPY_TIMEOUT_MAX_MINUTES: i64 = 1440;

pub fn clean_retention_days(days: i64) -> Result<i64, String> {
    if (RETENTION_MIN_DAYS..=RETENTION_MAX_DAYS).contains(&days) {
        Ok(days)
    } else {
        Err(format!(
            "数据保留时长需在 {RETENTION_MIN_DAYS} 至 {RETENTION_MAX_DAYS} 天之间"
        ))
    }
}

pub fn clean_append_copy_timeout_minutes(minutes: i64) -> Result<i64, String> {
    if (APPEND_COPY_TIMEOUT_MIN_MINUTES..=APPEND_COPY_TIMEOUT_MAX_MINUTES).contains(&minutes) {
        Ok(minutes)
    } else {
        Err(format!(
            "追加复制自动关闭时间需在 {APPEND_COPY_TIMEOUT_MIN_MINUTES} 至 {APPEND_COPY_TIMEOUT_MAX_MINUTES} 分钟之间"
        ))
    }
}

/// OpenAI 兼容接口基地址：去空白与结尾斜杠；允许本地 http（Ollama/vLLM）或远程 https。
pub fn clean_openai_base_url(url: String) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        Err("请输入 OpenAI 兼容接口地址".to_string())
    } else if !(url.starts_with("http://") || url.starts_with("https://")) {
        Err("接口地址需要以 http:// 或 https:// 开头".to_string())
    } else {
        Ok(url)
    }
}

pub fn clean_openai_model(model: String) -> Result<String, String> {
    let model = model.trim();
    if model.is_empty() {
        Err("请输入视觉模型名称".to_string())
    } else if model.chars().count() > 100 {
        Err("模型名称不能超过 100 个字符".to_string())
    } else {
        Ok(model.to_string())
    }
}

pub fn clean_panel_open_behavior(behavior: String) -> Result<String, String> {
    let behavior = behavior.trim();
    if behavior == "history" || behavior == "last_selected" {
        Ok(behavior.to_string())
    } else {
        Err("请选择有效的主窗口默认激活状态".to_string())
    }
}

pub fn clean_panel_layout(layout: String) -> Result<String, String> {
    let layout = layout.trim();
    if layout == "top" || layout == "side" {
        Ok(layout.to_string())
    } else {
        Err("请选择有效的主窗口布局".to_string())
    }
}

pub fn clean_ocr_mode(mode: String) -> Result<String, String> {
    let mode = mode.trim();
    if mode == "fast" || mode == "best" {
        Ok(mode.to_string())
    } else {
        Err("请选择有效的 OCR 识别模式".to_string())
    }
}

pub fn clean_ocr_engine(engine: String) -> Result<String, String> {
    let engine = engine.trim();
    if matches!(engine, "local" | "manga" | "openai") {
        Ok(engine.to_string())
    } else {
        Err("请选择有效的 OCR 识别引擎".to_string())
    }
}

pub fn clean_language(language: String) -> Result<String, String> {
    let language = language.trim();
    if matches!(
        language,
        "system" | "zh-CN" | "en" | "ja" | "ko" | "de" | "fr" | "es"
    ) {
        Ok(language.to_string())
    } else {
        Err("请选择有效的界面语言".to_string())
    }
}

pub fn clean_theme_preference(theme: &str) -> Result<String, String> {
    let theme = theme.trim().to_ascii_lowercase();
    if matches!(theme.as_str(), "system" | "light" | "dark") {
        Ok(theme)
    } else {
        Err("无效的主题偏好".to_string())
    }
}

pub fn clean_ocr_language_preference(lang: &str) -> Result<String, String> {
    let lang = lang.trim();
    if lang.is_empty() || lang.len() > 32 {
        return Err("无效的 OCR 识别语言偏好".to_string());
    }
    if lang
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Ok(lang.to_string())
    } else {
        Err("无效的 OCR 识别语言偏好".to_string())
    }
}

/// 无 Tauri 依赖的跨入口快捷键规范化与校验（至少包含 1 个修饰键 + 1 个主键）。
pub fn clean_shortcut_portable(shortcut: String) -> Result<String, String> {
    let compact: String = shortcut.split_whitespace().collect();
    if compact.is_empty() {
        return Err("请输入快捷键".to_string());
    }
    let parts: Vec<&str> = compact.split('+').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return Err("快捷键需要包含 Ctrl、Cmd、Alt 或 Shift 等修饰键".to_string());
    }
    let mut has_mod = false;
    let mut main_key_count = 0usize;
    for part in &parts {
        let lower = part.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "ctrl"
                | "control"
                | "cmd"
                | "command"
                | "super"
                | "meta"
                | "commandorcontrol"
                | "cmdorctrl"
                | "alt"
                | "option"
                | "shift"
        ) {
            has_mod = true;
        } else {
            main_key_count += 1;
        }
    }
    if !has_mod || main_key_count != 1 {
        return Err("快捷键格式无效，请同时按下修饰键和一个按键".to_string());
    }
    Ok(compact)
}

/// 两个快捷键是否冲突（大小写与空格无关）。
pub fn shortcuts_conflict(a: &str, b: &str) -> bool {
    a.split_whitespace()
        .collect::<String>()
        .eq_ignore_ascii_case(&b.split_whitespace().collect::<String>())
}

pub fn is_masked_secret(input: &str) -> bool {
    input.trim() == MASKED_SECRET_SENTINEL
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedSecret<'a> {
    KeepExisting,
    Clear,
    Replace(&'a str),
}

pub fn resolve_secret_input(input: &str) -> ResolvedSecret<'_> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        ResolvedSecret::Clear
    } else if trimmed == MASKED_SECRET_SENTINEL {
        ResolvedSecret::KeepExisting
    } else {
        ResolvedSecret::Replace(trimmed)
    }
}

pub fn is_local_noauth_endpoint(base_url: &str) -> bool {
    let trimmed = base_url.trim().to_ascii_lowercase();
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(&trimmed);
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

pub fn image_bytes_from_data_url(data_url: &str) -> Result<Vec<u8>, String> {
    let (_, encoded) = data_url
        .split_once(";base64,")
        .ok_or_else(|| "无效的图片 data URL".to_string())?;
    BASE64
        .decode(encoded.trim())
        .map_err(|e| format!("解析图片 base64 失败：{e}"))
}

pub fn safe_filename(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if cleaned.is_empty() {
        hash_text(input)
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_shortcut_validates_modifiers_and_conflicts() {
        assert!(clean_shortcut_portable("CommandOrControl+Shift+V".into()).is_ok());
        assert!(clean_shortcut_portable("V".into()).is_err());
        assert!(clean_shortcut_portable("Ctrl+Shift".into()).is_err());
        assert!(shortcuts_conflict(
            "CommandOrControl+Shift+V",
            "commandorcontrol + shift + v"
        ));
    }

    #[test]
    fn theme_and_ocr_lang_validators_work() {
        assert_eq!(clean_theme_preference("Dark").unwrap(), "dark");
        assert!(clean_theme_preference("neon").is_err());
        assert_eq!(clean_ocr_language_preference("zh-Hans").unwrap(), "zh-Hans");
        assert!(clean_ocr_language_preference("zh;DROP TABLE").is_err());
    }
}
