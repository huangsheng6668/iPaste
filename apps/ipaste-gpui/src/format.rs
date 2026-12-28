//! UI 纯函数格式化与解析工具（色值转换、时间文案、片段统计、域名提取、代码启发式）。

use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{rgb, Rgba};

/// 解析 `#RGB` 或 `#RRGGBB` 十六进制色值为 `(r, g, b)`。
pub fn parse_hex_color(raw: &str) -> Option<(u8, u8, u8)> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#')?;
    if !matches!(hex.len(), 3 | 6) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
            Some((r * 17, g * 17, b * 17))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((r, g, b))
        }
        _ => None,
    }
}

/// 将 `#RGB`/`#RRGGBB` 转换为 GPUI `Rgba`。
pub fn rgba_from_hex(raw: &str) -> Option<Rgba> {
    let (r, g, b) = parse_hex_color(raw)?;
    let packed = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    Some(rgb(packed))
}

/// 标准化大写 `#RRGGBB`。
pub fn color_hex_string(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// `rgb(r, g, b)` 格式。
pub fn color_rgb_string(r: u8, g: u8, b: u8) -> String {
    format!("rgb({r}, {g}, {b})")
}

/// `hsl(h, s%, l%)` 格式。
pub fn color_hsl_string(r: u8, g: u8, b: u8) -> String {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let d = max - min;
    let (h, s) = if d.abs() < f32::EPSILON {
        (0.0, 0.0)
    } else {
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let mut h = if (max - rf).abs() < f32::EPSILON {
            (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
        } else if (max - gf).abs() < f32::EPSILON {
            (bf - rf) / d + 2.0
        } else {
            (rf - gf) / d + 4.0
        };
        h *= 60.0;
        (h, s)
    };
    format!(
        "hsl({}, {}%, {}%)",
        h.round() as i32,
        (s * 100.0).round() as i32,
        (l * 100.0).round() as i32
    )
}

/// 计数徽章上限格式化（`> 99` 显示 `99+`）。
pub fn format_count_badge(count: usize) -> String {
    if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    }
}

/// 从 URL 提取主机名用于链接卡片与列表元信息。
pub fn extract_hostname(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .or_else(|| trimmed.strip_prefix("ftp://"))
        .unwrap_or(trimmed);
    let host_port = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let host = host_port
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(host_port);
    if host.is_empty() {
        trimmed.to_string()
    } else {
        host.to_string()
    }
}

/// 启发式识别文本片段是否像代码，用于图标与检查器代码井样式。
pub fn is_code_snippet(clip_type: &str, text: &str) -> bool {
    if clip_type == "code" || clip_type == "html" {
        return true;
    }
    if clip_type != "text" {
        return false;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let code_prefixes = [
        "fn ",
        "pub fn ",
        "async fn ",
        "struct ",
        "enum ",
        "impl ",
        "const ",
        "let ",
        "function ",
        "import ",
        "export ",
        "class ",
        "def ",
        "SELECT ",
        "curl ",
        "git ",
        "cargo ",
        "npm ",
        "<!DOCTYPE",
        "<html",
        "<div",
        "{",
    ];
    if code_prefixes.iter().any(|p| trimmed.starts_with(p)) {
        return true;
    }
    trimmed.contains(';')
        && (trimmed.contains("() {") || trimmed.contains("=> {") || trimmed.contains("::"))
}

/// 列表行紧凑统计元信息（如 `"52 字符"`、`"4 行 · 86 字符"`、域名或色值）。
pub fn clip_metric_text(clip_type: &str, text: &str, zh: bool) -> String {
    match clip_type {
        "image" => {
            if zh {
                "图片".to_string()
            } else {
                "Image".to_string()
            }
        }
        "color" => {
            if let Some((r, g, b)) = parse_hex_color(text) {
                color_hex_string(r, g, b)
            } else if zh {
                "颜色".to_string()
            } else {
                "Color".to_string()
            }
        }
        "link" => extract_hostname(text),
        _ => text_metric(text.chars().count(), text.lines().count().max(1), zh),
    }
}

pub(crate) fn text_metric(chars: usize, lines: usize, zh: bool) -> String {
    match (zh, lines > 1) {
        (true, true) => format!("{lines} 行 · {chars} 字符"),
        (false, true) => format!("{lines} lines · {chars} chars"),
        (true, false) => format!("{chars} 字符"),
        (false, false) => format!("{chars} chars"),
    }
}

/// 将 ISO-8601 UTC 时间戳格式化为紧凑人性化相对/短时间文本。
pub fn format_relative_time(iso: &str, zh: bool) -> String {
    let trimmed = iso.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((epoch_secs, month, day, hour, minute)) = parse_iso8601_utc(trimmed) {
        if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
            let now_secs = now.as_secs() as i64;
            let diff = now_secs - epoch_secs;
            if (0..60).contains(&diff) {
                return if zh { "刚刚" } else { "Just now" }.to_string();
            }
            if (60..3600).contains(&diff) {
                let mins = diff / 60;
                return if zh {
                    format!("{mins} 分钟前")
                } else {
                    format!("{mins}m ago")
                };
            }
            if (3600..86400).contains(&diff) {
                let hrs = diff / 3600;
                return if zh {
                    format!("{hrs} 小时前")
                } else {
                    format!("{hrs}h ago")
                };
            }
            if (86400..86400 * 7).contains(&diff) {
                let days = diff / 86400;
                return if zh {
                    format!("{days} 天前")
                } else {
                    format!("{days}d ago")
                };
            }
        }
        return format!("{month:02}-{day:02} {hour:02}:{minute:02}");
    }
    trimmed.chars().take(16).collect()
}

/// 纯 Rust 解析 `YYYY-MM-DD[T ]HH:MM:SS`（支持毫秒与 `Z` 后缀），返回 `(unix_secs, month, day, hour, minute)`。
fn parse_iso8601_utc(raw: &str) -> Option<(i64, u32, u32, u32, u32)> {
    if raw.len() < 16 {
        return None;
    }
    let bytes = raw.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    if bytes[13] != b':' {
        return None;
    }
    let year: i32 = raw.get(0..4)?.parse().ok()?;
    let month: u32 = raw.get(5..7)?.parse().ok()?;
    let day: u32 = raw.get(8..10)?.parse().ok()?;
    let hour: u32 = raw.get(11..13)?.parse().ok()?;
    let minute: u32 = raw.get(14..16)?.parse().ok()?;
    let second: u32 = if raw.len() >= 19 && bytes[16] == b':' {
        raw.get(17..19)?.parse().ok()?
    } else {
        0
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + (hour as i64) * 3_600 + (minute as i64) * 60 + (second as i64);
    Some((secs, month, day, hour, minute))
}

/// Howard Hinnant 公历日期转 Unix 纪元天数（零依赖精确计算）。
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// 平台主修饰键文案（macOS 显示 `⌘`，Windows/Linux 显示 `Ctrl`）。
pub const fn primary_mod_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⌘"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Ctrl"
    }
}

/// 截断长文本用于检查器安全预览（保持 UTF-8 字符边界完整）。
pub fn truncate_preview_body(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let head: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_parses_short_and_full_and_formats_rgb_hsl() {
        assert_eq!(parse_hex_color("#0F766E"), Some((15, 118, 110)));
        assert_eq!(parse_hex_color(" #0f8 "), Some((0, 255, 136)));
        assert_eq!(parse_hex_color("invalid"), None);
        for malformed in ["#中", "#中文", "#éa", "#+1+2+3"] {
            assert_eq!(parse_hex_color(malformed), None);
        }
        assert_eq!(color_hex_string(15, 118, 110), "#0F766E");
        assert_eq!(color_rgb_string(15, 118, 110), "rgb(15, 118, 110)");
        assert_eq!(color_hsl_string(15, 118, 110), "hsl(175, 77%, 26%)");
        assert!(rgba_from_hex("#0F766E").is_some());
    }

    #[test]
    fn hostname_code_and_metrics_format_cleanly() {
        assert_eq!(
            extract_hostname("https://example.invalid/ipaste-gpui-1.0.0?ref=1"),
            "example.invalid"
        );
        assert!(is_code_snippet("text", "fn main() { println!(\"hi\"); }"));
        assert!(!is_code_snippet("text", "普通剪贴板记录"));
        assert_eq!(clip_metric_text("text", "abc", true), "3 字符");
        assert_eq!(clip_metric_text("text", "a\nb", false), "2 lines · 3 chars");
        assert_eq!(format_count_badge(42), "42");
        assert_eq!(format_count_badge(120), "99+");
    }

    #[test]
    fn iso_time_parses_to_compact_display() {
        let formatted = format_relative_time("2025-01-15T09:30:00Z", true);
        assert!(!formatted.is_empty());
        assert_eq!(formatted, "01-15 09:30");
    }
}
