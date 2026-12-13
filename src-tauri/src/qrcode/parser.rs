//! 二维码载荷分类（URL / 非网页协议 / Wi-Fi / vCard / 纯文本）与 URL 安全校验。

use url::{Host, Url};

use crate::models::{
    QrBounds, QrCodeItem, QrPayloadKind, QrSecurityWarning, QrUrlInfo, QrWifiInfo,
};

/// 常见可执行文件或安装包后缀（全小写），命中时提示用户核验来源。
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    ".apk", ".exe", ".msi", ".dmg", ".pkg", ".ipa", ".bat", ".cmd", ".sh", ".ps1", ".scr", ".jar",
    ".zip", ".rar", ".7z", ".tar.gz", ".deb", ".rpm", ".appimage",
];

/// 常见短链域名（全小写），真实跳转目标不可见。
const SHORTENER_DOMAINS: &[&str] = &[
    "t.cn",
    "bit.ly",
    "tinyurl.com",
    "goo.gl",
    "ow.ly",
    "is.gd",
    "buff.ly",
    "cutt.ly",
    "rb.gy",
    "shorturl.at",
    "dwz.cn",
    "url.cn",
    "suo.im",
    "u.nu",
    "reurl.cc",
];

/// 无 `://` 但仍属于明确 URI 协议的白名单，避免把普通带冒号文本误判为协议。
const KNOWN_NON_SLASH_SCHEMES: &[&str] = &[
    "javascript",
    "data",
    "vbscript",
    "mailto",
    "tel",
    "sms",
    "geo",
    "ms-msdt",
    "about",
    "blob",
];

/// 解析单条二维码原始文本，识别内容类型与安全风险标记。
pub(super) fn parse_qr_code(raw_text: String, bounds: Option<QrBounds>) -> QrCodeItem {
    let trimmed = raw_text.trim();

    // Wi-Fi 与 vCard 均含冒号，必须在 Url::parse 之前优先匹配
    if let Some(wifi_info) = parse_wifi_payload(trimmed) {
        return QrCodeItem {
            raw_text,
            kind: QrPayloadKind::Wifi,
            url_info: None,
            wifi_info: Some(wifi_info),
            bounds,
        };
    }

    if is_vcard_payload(trimmed) {
        return QrCodeItem {
            raw_text,
            kind: QrPayloadKind::VCard,
            url_info: None,
            wifi_info: None,
            bounds,
        };
    }

    if let Ok(parsed) = Url::parse(trimmed) {
        let scheme = parsed.scheme();
        if (scheme == "http" || scheme == "https") && parsed.host().is_some() {
            let url_info = analyze_http_url(&parsed);
            return QrCodeItem {
                raw_text,
                kind: QrPayloadKind::Url,
                url_info: Some(url_info),
                wifi_info: None,
                bounds,
            };
        }

        if is_explicit_non_web_scheme(trimmed, scheme) {
            return QrCodeItem {
                raw_text,
                kind: QrPayloadKind::OtherScheme,
                url_info: None,
                wifi_info: None,
                bounds,
            };
        }
    }

    QrCodeItem {
        raw_text,
        kind: QrPayloadKind::Text,
        url_info: None,
        wifi_info: None,
        bounds,
    }
}

/// 打开外部链接前的强校验：仅放行包含有效主机的 http / https 链接。
pub(crate) fn validate_open_url(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("链接为空，无法打开".to_string());
    }

    let parsed = Url::parse(trimmed).map_err(|_| "不是有效的链接格式，无法打开".to_string())?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "出于安全限制，仅允许直接打开 http/https 网页链接，已阻止 {}:// 协议",
            scheme
        ));
    }

    if parsed.host().is_none() {
        return Err("链接缺少有效域名或主机地址，无法打开".to_string());
    }

    Ok(parsed.as_str().to_string())
}

fn is_explicit_non_web_scheme(trimmed: &str, scheme: &str) -> bool {
    if trimmed
        .get(scheme.len()..)
        .is_some_and(|rest| rest.starts_with("://"))
    {
        return true;
    }
    KNOWN_NON_SLASH_SCHEMES.contains(&scheme)
}

fn analyze_http_url(parsed: &Url) -> QrUrlInfo {
    let scheme = parsed.scheme().to_string();
    let host_str = parsed.host_str().unwrap_or_default().to_string();
    let file_name = extract_file_name(parsed);

    let mut warnings = Vec::new();

    if scheme == "http" {
        warnings.push(QrSecurityWarning::InsecureHttp);
    }

    if let Some(ref name) = file_name {
        let lower = name.to_ascii_lowercase();
        if EXECUTABLE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
            warnings.push(QrSecurityWarning::ExecutableDownload);
        }
    }

    match parsed.host() {
        Some(Host::Ipv4(_)) | Some(Host::Ipv6(_)) => {
            warnings.push(QrSecurityWarning::IpHost);
        }
        Some(Host::Domain(domain)) => {
            let lower_domain = domain.to_ascii_lowercase();
            if lower_domain
                .split('.')
                .any(|label| label.starts_with("xn--"))
            {
                warnings.push(QrSecurityWarning::PunycodeHost);
            }
            if is_shortener_domain(&lower_domain) {
                warnings.push(QrSecurityWarning::ShortenerDomain);
            }
        }
        None => {}
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        warnings.push(QrSecurityWarning::UserInfoInUrl);
    }

    // url crate 中 port() 仅在显式指定了非默认端口（非 80/443）时返回 Some
    if parsed.port().is_some() {
        warnings.push(QrSecurityWarning::NonStandardPort);
    }

    QrUrlInfo {
        normalized_url: parsed.as_str().to_string(),
        scheme,
        host: host_str,
        file_name,
        warnings,
    }
}

fn extract_file_name(parsed: &Url) -> Option<String> {
    let last_segment = parsed.path_segments()?.rev().find(|seg| !seg.is_empty())?;
    if last_segment.contains('.') {
        Some(last_segment.to_string())
    } else {
        None
    }
}

fn is_shortener_domain(lower_domain: &str) -> bool {
    SHORTENER_DOMAINS.iter().any(|&shortener| {
        lower_domain == shortener
            || lower_domain
                .strip_suffix(shortener)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn is_vcard_payload(trimmed: &str) -> bool {
    let upper_prefix: String = trimmed.chars().take(12).collect::<String>().to_ascii_uppercase();
    upper_prefix.starts_with("BEGIN:VCARD") || upper_prefix.starts_with("MECARD:")
}

/// 解析标准 `WIFI:T:WPA;S:Lab;P:123456;;` 字符串，支持反斜杠转义。
fn parse_wifi_payload(trimmed: &str) -> Option<QrWifiInfo> {
    let prefix = trimmed.get(..5)?;
    if !prefix.eq_ignore_ascii_case("WIFI:") {
        return None;
    }

    let body = &trimmed[5..];
    let mut ssid: Option<String> = None;
    let mut security: Option<String> = None;
    let mut password: Option<String> = None;

    for token in split_wifi_tokens(body) {
        if token.is_empty() {
            continue;
        }
        let Some((key, raw_val)) = token.split_once(':') else {
            continue;
        };
        let val = unescape_wifi_value(raw_val);
        match key.to_ascii_uppercase().as_str() {
            "S" => ssid = Some(val),
            "T" if !val.is_empty() => security = Some(val),
            "P" if !val.is_empty() => password = Some(val),
            _ => {}
        }
    }

    Some(QrWifiInfo {
        ssid: ssid?,
        security,
        password,
    })
}

fn split_wifi_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push('\\');
            current.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == ';' {
            tokens.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn unescape_wifi_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            } else {
                out.push('\\');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod parser_tests {
    use super::{parse_qr_code, validate_open_url};
    use crate::models::{QrPayloadKind, QrSecurityWarning};

    #[test]
    fn parses_https_apk_download_url_with_warning() {
        let item = parse_qr_code("https://cdn.example.com/releases/demo-v1.apk".to_string(), None);
        assert_eq!(item.kind, QrPayloadKind::Url);
        let info = item.url_info.expect("url_info expected");
        assert_eq!(info.host, "cdn.example.com");
        assert_eq!(info.file_name.as_deref(), Some("demo-v1.apk"));
        assert!(info.warnings.contains(&QrSecurityWarning::ExecutableDownload));
        assert!(!info.warnings.contains(&QrSecurityWarning::InsecureHttp));
    }

    #[test]
    fn detects_http_ip_userinfo_punycode_shortener_and_port_warnings() {
        let ip_http = parse_qr_code("http://192.168.1.10:8080/app.exe".to_string(), None);
        let info = ip_http.url_info.expect("url_info expected");
        assert!(info.warnings.contains(&QrSecurityWarning::InsecureHttp));
        assert!(info.warnings.contains(&QrSecurityWarning::IpHost));
        assert!(info.warnings.contains(&QrSecurityWarning::NonStandardPort));
        assert!(info.warnings.contains(&QrSecurityWarning::ExecutableDownload));

        let userinfo = parse_qr_code("https://a.com@evil.com/login".to_string(), None);
        let info = userinfo.url_info.expect("url_info expected");
        assert_eq!(info.host, "evil.com");
        assert!(info.warnings.contains(&QrSecurityWarning::UserInfoInUrl));

        let punycode = parse_qr_code("https://xn--80ak6aa92e.com/dl".to_string(), None);
        let info = punycode.url_info.expect("url_info expected");
        assert!(info.warnings.contains(&QrSecurityWarning::PunycodeHost));

        let shortener = parse_qr_code("https://bit.ly/3xDemo".to_string(), None);
        let info = shortener.url_info.expect("url_info expected");
        assert!(info.warnings.contains(&QrSecurityWarning::ShortenerDomain));
    }

    #[test]
    fn classifies_non_web_schemes_and_plain_text() {
        for raw in [
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "intent://scan/#Intent;scheme=zxing;end",
            "market://details?id=com.example.app",
        ] {
            let item = parse_qr_code(raw.to_string(), None);
            assert_eq!(item.kind, QrPayloadKind::OtherScheme, "failed on {raw}");
            assert!(item.url_info.is_none());
        }

        for plain in ["hello world", "备注: 测试文本", "Note: call me at 5"] {
            let item = parse_qr_code(plain.to_string(), None);
            assert_eq!(item.kind, QrPayloadKind::Text, "failed on {plain}");
        }
    }

    #[test]
    fn parses_wifi_and_vcard_payloads() {
        let wifi = parse_qr_code("WIFI:T:WPA;S:Lab;P:123456;;".to_string(), None);
        assert_eq!(wifi.kind, QrPayloadKind::Wifi);
        let info = wifi.wifi_info.expect("wifi_info expected");
        assert_eq!(info.ssid, "Lab");
        assert_eq!(info.security.as_deref(), Some("WPA"));
        assert_eq!(info.password.as_deref(), Some("123456"));

        let vcard = parse_qr_code(
            "BEGIN:VCARD\nVERSION:3.0\nFN:Alice\nEND:VCARD".to_string(),
            None,
        );
        assert_eq!(vcard.kind, QrPayloadKind::VCard);
    }

    #[test]
    fn validate_open_url_allows_http_https_and_blocks_others() {
        assert_eq!(
            validate_open_url("  https://example.com/app.apk  ").unwrap(),
            "https://example.com/app.apk"
        );
        assert!(validate_open_url("http://example.com").is_ok());

        for blocked in [
            "file:///etc/passwd",
            "intent://example.com",
            "javascript:alert(1)",
            "market://details?id=a",
            "",
            "not a url",
        ] {
            assert!(validate_open_url(blocked).is_err(), "should reject {blocked}");
        }
    }
}
