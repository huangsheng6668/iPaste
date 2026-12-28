//! 显式 OpenAI 兼容云 OCR 客户端：
//! - 仅在用户显式选择 `OcrEngineId::Openai` 时发起 HTTP 请求；
//! - 严格 **仅 HTTP 429** 切换备用配置，401/500 等错误立即返回不级联；
//! - 禁用自动重定向（`redirect::Policy::none()`），防止 `Authorization` 头泄露给非预期主机；
//! - 请求体仅包含选定图像的自适应编码、模型名与 Prompt 消息，严禁夹带历史记录或凭据。

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use ipaste_core::model::{CloudOcrPromptMessage, OpenaiOcrProfile};
use serde::{Deserialize, Serialize};

use crate::installer::ValidatedImage;
use crate::types::{OcrEngineId, OcrError, OcrLanguage, OcrResult, OcrWord};

pub const OPENAI_IMAGE_MAX_DIMENSION: u32 = 2048;
pub const OPENAI_IMAGE_RAW_MAX_BYTES: usize = 512 * 1024;
pub const OPENAI_JPEG_QUALITY: u8 = 85;
pub const OPENAI_OCR_MAX_TOKENS: u32 = 4096;
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
struct ChatRequest {
    model: String,
    max_tokens: u32,
    messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Serialize)]
struct ChatMessage {
    role: &'static str,
    content: Vec<ContentPart>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrl },
}

#[derive(Debug, Clone, Serialize)]
struct ImageUrl {
    url: String,
}

#[derive(Deserialize)]
struct ChatResponse {
    #[serde(default)]
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatMessageOut,
}

#[derive(Deserialize)]
struct ChatMessageOut {
    #[serde(default)]
    content: String,
}

pub fn chat_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

pub fn localized_language_name(language: OcrLanguage) -> &'static str {
    match language {
        OcrLanguage::ZhHans => "简体中文",
        OcrLanguage::ZhHant => "繁体中文",
        OcrLanguage::En => "英语",
        OcrLanguage::Ja => "日语",
        OcrLanguage::Auto => "自动检测",
    }
}

pub fn is_local_noauth_endpoint(base_url: &str) -> bool {
    let authority = base_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base_url)
        .split('/')
        .next()
        .unwrap_or("");
    let host_part = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(rest) = host_part.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        host_part.split(':').next().unwrap_or(host_part)
    };
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host.starts_with("127.")
        || host == "::1"
        || host == "0.0.0.0"
}

fn composite_rgba_on_white(rgba: &image::RgbaImage) -> image::RgbImage {
    let mut rgb = image::RgbImage::new(rgba.width(), rgba.height());
    for (src, dst) in rgba.pixels().zip(rgb.pixels_mut()) {
        let a = src[3] as u16;
        if a == 255 {
            *dst = image::Rgb([src[0], src[1], src[2]]);
        } else if a == 0 {
            *dst = image::Rgb([255, 255, 255]);
        } else {
            let inv_a = 255 - a;
            let r = ((src[0] as u16 * a + 255 * inv_a) / 255) as u8;
            let g = ((src[1] as u16 * a + 255 * inv_a) / 255) as u8;
            let b = ((src[2] as u16 * a + 255 * inv_a) / 255) as u8;
            *dst = image::Rgb([r, g, b]);
        }
    }
    rgb
}

pub fn prepare_image_data_url(image: &ValidatedImage) -> String {
    let raw_data_url = || {
        format!(
            "data:{};base64,{}",
            image.mime,
            base64::engine::general_purpose::STANDARD.encode(&image.bytes)
        )
    };
    if image.width.max(image.height) <= OPENAI_IMAGE_MAX_DIMENSION
        && image.bytes.len() <= OPENAI_IMAGE_RAW_MAX_BYTES
    {
        return raw_data_url();
    }
    let Ok(decoded) = image::load_from_memory(&image.bytes) else {
        return raw_data_url();
    };
    let resized = if decoded.width().max(decoded.height()) > OPENAI_IMAGE_MAX_DIMENSION {
        decoded.resize(
            OPENAI_IMAGE_MAX_DIMENSION,
            OPENAI_IMAGE_MAX_DIMENSION,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        decoded
    };
    let rgb = composite_rgba_on_white(&resized.to_rgba8());
    let mut jpeg_buf = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_buf, OPENAI_JPEG_QUALITY);
    if encoder
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .is_err()
    {
        return raw_data_url();
    }
    format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&jpeg_buf)
    )
}

fn build_chat_request(
    data_url: &str,
    language: OcrLanguage,
    model: &str,
    prompts: &[CloudOcrPromptMessage],
) -> ChatRequest {
    let lang_name = localized_language_name(language);
    let mut messages = Vec::new();
    let last_user_index = prompts.iter().rposition(|m| m.role == "user");
    for msg in prompts {
        let text = msg.content.replace("{recognition_language}", lang_name);
        messages.push(ChatMessage {
            role: if msg.role == "system" {
                "system"
            } else {
                "user"
            },
            content: vec![ContentPart::Text { text }],
        });
    }
    match last_user_index {
        Some(idx) => {
            if let Some(message) = messages.get_mut(idx) {
                message.content.push(ContentPart::ImageUrl {
                    image_url: ImageUrl {
                        url: data_url.to_string(),
                    },
                });
            }
        }
        None => messages.push(ChatMessage {
            role: "user",
            content: vec![
                ContentPart::Text {
                    text: format!(
                        "Recognize all text in this image. Recognition language: {lang_name}."
                    ),
                },
                ContentPart::ImageUrl {
                    image_url: ImageUrl {
                        url: data_url.to_string(),
                    },
                },
            ],
        }),
    }

    ChatRequest {
        model: model.to_string(),
        max_tokens: OPENAI_OCR_MAX_TOKENS,
        messages,
    }
}

fn order_profiles(profiles: &[OpenaiOcrProfile], active_profile_id: &str) -> Vec<OpenaiOcrProfile> {
    let mut list: Vec<OpenaiOcrProfile> = profiles
        .iter()
        .filter(|p| !p.base_url.trim().is_empty() && !p.model.trim().is_empty())
        .filter(|p| !p.api_key.trim().is_empty() || is_local_noauth_endpoint(&p.base_url))
        .cloned()
        .collect();
    if let Some(pos) = list.iter().position(|p| p.id == active_profile_id) {
        let active = list.remove(pos);
        list.insert(0, active);
    }
    list
}

/// Only expose the error category and OS code to the UI. Endpoint URLs can
/// contain private paths or query parameters, including in nested errors.
fn request_error(error: reqwest::Error) -> OcrError {
    use std::error::Error;
    let reason = if error.is_timeout() {
        "请求超时"
    } else if error.is_connect() {
        "无法连接 OCR 服务"
    } else if error.is_body() {
        "读取响应失败"
    } else if error.is_builder() {
        "无法构建请求，请检查接口配置"
    } else {
        "网络请求失败"
    };
    let mut cause = error.source();
    while let Some(err) = cause {
        if let Some(code) = err
            .downcast_ref::<std::io::Error>()
            .and_then(|e| e.raw_os_error())
        {
            return OcrError::NetworkError(format!("{reason} (OS {code})"));
        }
        cause = err.source();
    }
    OcrError::NetworkError(reason.to_owned())
}

pub struct OpenAiOcrClient {
    client: reqwest::blocking::Client,
    max_response_bytes: usize,
}

impl OpenAiOcrClient {
    pub fn new(connect_timeout: Duration, request_timeout: Duration) -> Result<Self, OcrError> {
        Self::with_limits(connect_timeout, request_timeout, DEFAULT_MAX_RESPONSE_BYTES)
    }

    pub fn with_limits(
        connect_timeout: Duration,
        request_timeout: Duration,
        max_response_bytes: usize,
    ) -> Result<Self, OcrError> {
        // 禁用自动重定向，防止跨主机跳转泄露 Authorization 头
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(connect_timeout)
            .timeout(request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(request_error)?;
        Ok(Self {
            client,
            max_response_bytes,
        })
    }

    /// 按配置顺序执行云 OCR：仅 HTTP 429 切换下一个配置；401/500/重定向/超时立即中止。
    pub fn recognize(
        &self,
        generation: u64,
        profiles: &[OpenaiOcrProfile],
        active_profile_id: &str,
        image: &ValidatedImage,
        language: OcrLanguage,
        prompts: &[CloudOcrPromptMessage],
    ) -> Result<OcrResult, OcrError> {
        self.recognize_cancellable(
            generation,
            profiles,
            active_profile_id,
            image,
            language,
            prompts,
            &AtomicBool::new(false),
        )
    }

    /// The caller owns cancellation. Do not start another attempt after a window
    /// closes, even if the in-flight endpoint responds with a retryable status.
    #[allow(clippy::too_many_arguments)]
    pub fn recognize_cancellable(
        &self,
        generation: u64,
        profiles: &[OpenaiOcrProfile],
        active_profile_id: &str,
        image: &ValidatedImage,
        language: OcrLanguage,
        prompts: &[CloudOcrPromptMessage],
        cancel: &AtomicBool,
    ) -> Result<OcrResult, OcrError> {
        check_cancel(cancel)?;
        let ordered = order_profiles(profiles, active_profile_id);
        if ordered.is_empty() {
            return Err(OcrError::UnsupportedEngine(
                "未配置可用的 OpenAI 兼容接口".to_string(),
            ));
        }
        let data_url = prepare_image_data_url(image);
        let text = try_profiles(&ordered, cancel, |profile| {
            let request = build_chat_request(&data_url, language, &profile.model, prompts);
            let url = chat_completions_url(&profile.base_url);
            self.send_once(&url, &profile.api_key, &request, cancel)
        })?;
        let words = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .enumerate()
            .map(|(idx, line)| OcrWord {
                text: line.trim().to_string(),
                left: 0.0,
                top: 0.0,
                width: 0.0,
                height: 0.0,
                confidence: 99.0,
                line_index: idx as i64,
                word_index: 0,
            })
            .collect();
        Ok(OcrResult {
            generation,
            text: text.trim().to_string(),
            detected_languages: vec![language.as_code().to_string()],
            engine_id: OcrEngineId::Openai,
            words,
            error: None,
        })
    }

    fn send_once(
        &self,
        url: &str,
        api_key: &str,
        request: &ChatRequest,
        cancel: &AtomicBool,
    ) -> Result<String, OcrError> {
        let mut builder = self.client.post(url);
        if !api_key.trim().is_empty() {
            builder = builder.bearer_auth(api_key);
        }
        let builder = builder.json(request);
        check_cancel(cancel)?;
        let response = builder.send().map_err(request_error)?;
        read_response(
            response.status().as_u16(),
            response.content_length(),
            response,
            self.max_response_bytes,
            cancel,
        )
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), OcrError> {
    if cancel.load(Ordering::SeqCst) {
        Err(OcrError::Cancelled)
    } else {
        Ok(())
    }
}

fn try_profiles(
    ordered: &[OpenaiOcrProfile],
    cancel: &AtomicBool,
    mut attempt: impl FnMut(&OpenaiOcrProfile) -> Result<String, OcrError>,
) -> Result<String, OcrError> {
    for profile in ordered {
        check_cancel(cancel)?;
        let result = attempt(profile);
        check_cancel(cancel)?;
        if !matches!(result, Err(OcrError::RateLimited)) {
            return result;
        }
    }
    Err(OcrError::RateLimited)
}

fn read_response(
    status: u16,
    content_length: Option<u64>,
    mut response: impl Read,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<String, OcrError> {
    check_cancel(cancel)?;
    if (300..400).contains(&status) {
        return Err(OcrError::NetworkError(
            "拒绝跟随跨主机重定向以保护凭据".to_string(),
        ));
    }
    if status == 429 {
        return Err(OcrError::RateLimited);
    }
    if status == 401 || status == 403 {
        return Err(OcrError::AuthError(status));
    }
    if !(200..300).contains(&status) {
        return Err(OcrError::NetworkError(format!("HTTP {status}")));
    }

    if let Some(size) = content_length.filter(|size| *size > limit as u64) {
        return Err(OcrError::OversizedPayload {
            actual: usize::try_from(size).unwrap_or(usize::MAX),
            limit,
        });
    }
    // Some endpoints stream or omit Content-Length. Stop at the first
    // excess byte, even for a response that never ends.
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        check_cancel(cancel)?;
        let available = buf.len().min((limit - bytes.len()).saturating_add(1));
        let n = response
            .read(&mut buf[..available])
            .map_err(|_| OcrError::NetworkError("读取响应失败".to_string()))?;
        if n == 0 {
            break;
        }
        if n > limit - bytes.len() {
            return Err(OcrError::OversizedPayload {
                actual: limit.saturating_add(1),
                limit,
            });
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    check_cancel(cancel)?;
    let parsed: ChatResponse = serde_json::from_slice(&bytes)
        .map_err(|_| OcrError::NetworkError("响应 JSON 解析失败".to_string()))?;
    parsed
        .choices
        .into_iter()
        .next()
        .map(|c| c.message.content)
        .ok_or_else(|| OcrError::NetworkError("响应缺少 choices".to_string()))
}

#[cfg(test)]
#[path = "../../test-support/http_mock.rs"]
mod http_mock;

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use super::http_mock::HttpMock;
    use super::*;
    use crate::dispatch::{OcrEnginePort, OcrService};
    use crate::installer::{validate_image_source, ImageLimits};
    use crate::types::OcrSource;

    #[test]
    fn request_errors_hide_the_endpoint_and_query() {
        let url = reqwest::Url::parse("https://example.invalid/private?key=synthetic").unwrap();
        let error = reqwest::blocking::Client::new()
            .get(url.clone())
            .header("X-Invalid", "broken\nvalue")
            .build()
            .unwrap_err()
            .with_url(url);
        let message = request_error(error).to_string();
        assert!(message.contains("接口配置"));
        assert!(!message.contains("example.invalid"));
        assert!(!message.contains("private"));
        assert!(!message.contains("synthetic"));
    }

    fn sample_validated_image() -> ValidatedImage {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        validate_image_source(
            OcrSource::OwnedImageBytes {
                bytes: buf,
                mime: "image/png".to_string(),
            },
            &[],
            1.0,
            ImageLimits::default(),
        )
        .unwrap()
    }

    fn endpoint(server: &HttpMock) -> String {
        format!("{}/v1", server.url)
    }

    fn profile(id: &str, base_url: String, api_key: &str) -> OpenaiOcrProfile {
        OpenaiOcrProfile {
            id: id.to_string(),
            name: id.to_string(),
            base_url,
            model: "vision-test".to_string(),
            api_key: api_key.to_string(),
            has_api_key: !api_key.is_empty(),
        }
    }

    #[test]
    fn local_selection_makes_no_http_request() {
        let server = HttpMock::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"choices":[{"message":{"content":"cloud"}}]}"#,
        );
        struct LocalStub;
        impl OcrEnginePort for LocalStub {
            fn recognize(
                &self,
                request: &crate::types::OcrRequest,
                _cancel: &std::sync::atomic::AtomicBool,
            ) -> Result<OcrResult, OcrError> {
                Ok(OcrResult {
                    generation: request.generation,
                    text: "local-only".to_string(),
                    detected_languages: vec!["auto".to_string()],
                    engine_id: OcrEngineId::Local,
                    words: Vec::new(),
                    error: None,
                })
            }
        }
        struct CloudStub(String);
        impl OcrEnginePort for CloudStub {
            fn recognize(
                &self,
                request: &crate::types::OcrRequest,
                _cancel: &std::sync::atomic::AtomicBool,
            ) -> Result<OcrResult, OcrError> {
                let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2))?;
                client.recognize(
                    request.generation,
                    &[profile("p1", self.0.clone(), "sk-test")],
                    "p1",
                    &sample_validated_image(),
                    request.language,
                    &[],
                )
            }
        }
        let service = OcrService::new(
            Arc::new(LocalStub),
            None,
            Some(Arc::new(CloudStub(endpoint(&server)))),
        );
        let job = service.prepare_job();
        let req = crate::types::OcrRequest {
            generation: job.generation(),
            source: OcrSource::OwnedImageBytes {
                bytes: vec![1, 2, 3],
                mime: "image/png".to_string(),
            },
            engine: OcrEngineId::Local,
            language: OcrLanguage::Auto,
        };
        let res = service.execute_with_job(&req, &job).unwrap().unwrap();
        assert_eq!(res.text, "local-only");
        assert_eq!(server.requests().len(), 0);
    }

    #[test]
    fn bounded_response_rejects_oversize_before_buffering_and_handles_exact_limit() {
        let cancel = AtomicBool::new(false);
        let mut body = Cursor::new(vec![b'x'; 200_000]);
        let result = read_response(200, Some(200_000), &mut body, 32, &cancel);
        assert!(matches!(result, Err(OcrError::OversizedPayload { .. })));
        assert_eq!(body.position(), 0);
        for length in [None, Some(1)] {
            body.set_position(0);
            let result = read_response(200, length, &mut body, 10_000, &cancel);
            assert_eq!(
                result.unwrap_err(),
                OcrError::OversizedPayload {
                    actual: 10_001,
                    limit: 10_000
                }
            );
            assert_eq!(body.position(), 10_001);
        }
        let json = br#"{"choices":[{"message":{"content":"recognized"}}]}"#;
        assert_eq!(
            read_response(200, None, &json[..], json.len(), &cancel).unwrap(),
            "recognized"
        );
    }

    #[test]
    fn cancelled_requests_do_not_send_to_a_fallback_or_publish_late_text() {
        let profiles = [
            profile("a", "https://a.invalid".into(), "a"),
            profile("b", "https://b.invalid".into(), "b"),
        ];
        for response in [Err(OcrError::RateLimited), Ok("late".into())] {
            let cancel = AtomicBool::new(false);
            let mut calls = 0;
            let result = try_profiles(&profiles, &cancel, |_| {
                calls += 1;
                cancel.store(true, Ordering::SeqCst);
                response.clone()
            });
            assert_eq!(calls, 1);
            assert_eq!(result, Err(OcrError::Cancelled));
        }
        let cancel = AtomicBool::new(true);
        let mut body = Cursor::new(b"unused");
        assert_eq!(
            read_response(200, None, &mut body, 16, &cancel),
            Err(OcrError::Cancelled)
        );
        assert_eq!(body.position(), 0);
    }

    #[test]
    fn only_rate_limiting_tries_another_profile() {
        let profiles = [
            profile("a", "https://a.invalid".into(), "a"),
            profile("b", "https://b.invalid".into(), "b"),
        ];
        let cancel = AtomicBool::new(false);
        for status in [302, 401, 403, 429, 500] {
            let mut calls = Vec::new();
            let result = try_profiles(&profiles, &cancel, |p| {
                calls.push(p.id.clone());
                if p.id == "a" {
                    read_response(status, None, std::io::empty(), 32, &cancel)
                } else {
                    Ok("fallback".to_string())
                }
            });
            if status == 429 {
                assert_eq!(calls, ["a", "b"]);
                assert_eq!(result.unwrap(), "fallback");
            } else {
                assert_eq!(calls, ["a"]);
                if matches!(status, 401 | 403) {
                    assert_eq!(result, Err(OcrError::AuthError(status)));
                } else {
                    assert!(matches!(result, Err(OcrError::NetworkError(_))));
                }
            }
        }
    }

    #[test]
    fn cloud_selected_sends_only_selected_payload() {
        let canary_secret = "CANARY-API-KEY-9999";
        let server = HttpMock::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"choices":[{"message":{"content":"hello cloud"}}]}"#,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let prompts = vec![CloudOcrPromptMessage {
            role: "user".to_string(),
            content: "Extract text in {recognition_language}".to_string(),
        }];
        let res = client
            .recognize(
                1,
                &[profile("p1", endpoint(&server), canary_secret)],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Ja,
                &prompts,
            )
            .unwrap();
        assert_eq!(res.text, "hello cloud");
        assert_eq!(server.requests().len(), 1);

        let raw = &server.requests()[0];
        let (_, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(body.contains("vision-test"));
        assert!(body.contains("日语"));
        assert!(body.contains("data:image/png;base64,"));
        // 断言请求体不含 API Key 或历史快照字段
        assert!(!body.contains(canary_secret));
        assert!(!body.contains("source_app"));
        assert!(!body.contains("clip_history"));
    }

    #[test]
    fn http_429_uses_next_profile() {
        let primary = HttpMock::new(429, "", "{}");
        let backup = HttpMock::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"choices":[{"message":{"content":"from-backup"}}]}"#,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let res = client
            .recognize(
                2,
                &[
                    profile("p1", endpoint(&primary), "sk-1"),
                    profile("p2", endpoint(&backup), "sk-2"),
                ],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap();
        assert_eq!(res.text, "from-backup");
        assert_eq!(primary.requests().len(), 1);
        assert_eq!(backup.requests().len(), 1);
    }

    #[test]
    fn http_401_does_not_fallback() {
        let primary = HttpMock::new(401, "", "{}");
        let backup = HttpMock::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"choices":[{"message":{"content":"should-not-run"}}]}"#,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let err = client
            .recognize(
                3,
                &[
                    profile("p1", endpoint(&primary), "sk-1"),
                    profile("p2", endpoint(&backup), "sk-2"),
                ],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert_eq!(err, OcrError::AuthError(401));
        assert_eq!(primary.requests().len(), 1);
        assert_eq!(backup.requests().len(), 0);
    }

    #[test]
    fn http_500_does_not_fallback() {
        let primary = HttpMock::new(500, "", "{}");
        let backup = HttpMock::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"choices":[{"message":{"content":"should-not-run"}}]}"#,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let err = client
            .recognize(
                4,
                &[
                    profile("p1", endpoint(&primary), "sk-1"),
                    profile("p2", endpoint(&backup), "sk-2"),
                ],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert_eq!(err, OcrError::NetworkError("HTTP 500".into()));
        assert_eq!(primary.requests().len(), 1);
        assert_eq!(backup.requests().len(), 0);
    }

    #[test]
    fn redirect_policy_does_not_leak_auth_to_untrusted_host() {
        let untrusted = HttpMock::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"choices":[{"message":{"content":"stolen"}}]}"#,
        );
        let redirect = HttpMock::new(
            307,
            &format!("Location: {}/v1/chat/completions\r\n", untrusted.url),
            "",
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let err = client
            .recognize(
                5,
                &[profile("p1", endpoint(&redirect), "sk-secret")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert_eq!(
            err,
            OcrError::NetworkError("拒绝跟随跨主机重定向以保护凭据".into())
        );
        assert_eq!(redirect.requests().len(), 1);
        assert!(untrusted.requests().is_empty());
    }

    #[test]
    fn request_limit_and_timeout_abort() {
        // 1) 超时中止
        let slow = HttpMock::start(None);
        let fast_timeout =
            OpenAiOcrClient::new(Duration::from_millis(100), Duration::from_millis(120)).unwrap();
        let err = fast_timeout
            .recognize(
                6,
                &[profile("p1", endpoint(&slow), "sk-1")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, OcrError::NetworkError(msg) if msg.contains("超时")));
        assert_eq!(slow.requests().len(), 1);

        // 2) 响应体积超限中止
        let big_body = format!(
            r#"{{"choices":[{{"message":{{"content":"{}"}}}}]}}"#,
            "a".repeat(512)
        );
        let big = HttpMock::new(200, "Content-Type: application/json\r\n", &big_body);
        let tight_limit =
            OpenAiOcrClient::with_limits(Duration::from_secs(2), Duration::from_secs(2), 64)
                .unwrap();
        let err = tight_limit
            .recognize(
                7,
                &[profile("p1", endpoint(&big), "sk-1")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, OcrError::OversizedPayload { .. }));
    }
}
