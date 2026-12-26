//! 显式 OpenAI 兼容云 OCR 客户端：
//! - 仅在用户显式选择 `OcrEngineId::Openai` 时发起 HTTP 请求；
//! - 严格 **仅 HTTP 429** 切换备用配置，401/500 等错误立即返回不级联；
//! - 禁用自动重定向（`redirect::Policy::none()`），防止 `Authorization` 头泄露给非预期主机；
//! - 请求体仅包含选定图像的自适应编码、模型名与 Prompt 消息，严禁夹带历史记录或凭据。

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
            .map_err(|e| OcrError::NetworkError(e.to_string()))?;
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
        let ordered = order_profiles(profiles, active_profile_id);
        if ordered.is_empty() {
            return Err(OcrError::UnsupportedEngine(
                "未配置可用的 OpenAI 兼容接口".to_string(),
            ));
        }

        let data_url = prepare_image_data_url(image);
        let mut saw_rate_limit = false;

        for profile in &ordered {
            let request = build_chat_request(&data_url, language, &profile.model, prompts);
            let url = chat_completions_url(&profile.base_url);
            match self.send_once(&url, &profile.api_key, &request) {
                Ok(text) => {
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
                    return Ok(OcrResult {
                        generation,
                        text: text.trim().to_string(),
                        detected_languages: vec![language.as_code().to_string()],
                        engine_id: OcrEngineId::Openai,
                        words,
                        error: None,
                    });
                }
                Err(OcrError::RateLimited) => {
                    saw_rate_limit = true;
                    continue;
                }
                Err(other) => return Err(other),
            }
        }

        if saw_rate_limit {
            Err(OcrError::RateLimited)
        } else {
            Err(OcrError::NetworkError(
                "所有云 OCR 接口均不可用".to_string(),
            ))
        }
    }

    fn send_once(
        &self,
        url: &str,
        api_key: &str,
        request: &ChatRequest,
    ) -> Result<String, OcrError> {
        let mut builder = self.client.post(url);
        if !api_key.trim().is_empty() {
            builder = builder.bearer_auth(api_key);
        }
        let response = builder
            .json(request)
            .send()
            .map_err(|e| OcrError::NetworkError(e.to_string()))?;

        let status = response.status().as_u16();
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

        let bytes = response
            .bytes()
            .map_err(|e| OcrError::NetworkError(e.to_string()))?;
        if bytes.len() > self.max_response_bytes {
            return Err(OcrError::OversizedPayload {
                actual: bytes.len(),
                limit: self.max_response_bytes,
            });
        }
        let parsed: ChatResponse = serde_json::from_slice(&bytes)
            .map_err(|_| OcrError::NetworkError("响应 JSON 解析失败".to_string()))?;
        parsed
            .choices
            .into_iter()
            .next()
            .map(|c| c.message.content)
            .ok_or_else(|| OcrError::NetworkError("响应缺少 choices".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use super::*;
    use crate::dispatch::{OcrEnginePort, OcrService};
    use crate::installer::{validate_image_source, ImageLimits};
    use crate::types::OcrSource;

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

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let mut content_length = 0usize;
        let mut header_end = None;
        while let Ok(n) = stream.read(&mut tmp) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if header_end.is_none() {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    for line in headers.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("content-length") {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                }
            }
            if let Some(end) = header_end {
                if buf.len() >= end + content_length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    }

    fn spawn_mock_server(
        status: u16,
        extra_headers: &'static str,
        body: String,
        delay: Duration,
    ) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let hits_c = Arc::clone(&hits);
        let captured_c = Arc::clone(&captured);

        thread::spawn(move || {
            // 持续接受连接直到 listener 被丢弃，每次请求都走完整的「读取-响应-等待对端关闭」流程。
            while let Ok((mut stream, _)) = listener.accept() {
                let raw = read_http_request(&mut stream);
                hits_c.fetch_add(1, Ordering::SeqCst);
                captured_c.lock().unwrap().push(raw);
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                let resp = format!(
                    "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}",
                    body.len()
                );
                respond_then_wait_for_peer_close(&mut stream, &resp);
            }
        });

        (format!("http://{addr}/v1"), hits, captured)
    }

    /// 写出响应，等对端先关闭连接，然后才释放套接字。
    ///
    /// 根因：响应带有 `Connection: close`，客户端读完响应会立刻关闭自己这一端。此前 mock 服务端写完
    /// 响应就 drop `TcpStream`，两端几乎同时关闭。Windows 的回环 TCP 在这种「同时关闭」下会随机
    /// 让客户端读不到已写出的响应，只看到 `Os { code: 10054, kind: ConnectionReset }` 或一直等到超时。
    /// 这与 flush 无关（服务端 `write_all` + `flush` 均成功，改用 `shutdown(Write)` 后再关闭同样复现），
    /// 也不经过代理。因此这里不主动关闭：写出并 flush 后持续读取，直到读到 EOF（对端已关闭）或
    /// 读超时，再释放套接字。
    fn respond_then_wait_for_peer_close(stream: &mut TcpStream, resp: &str) {
        let _ = stream.set_nodelay(true);
        if stream
            .write_all(resp.as_bytes())
            .and_then(|_| stream.flush())
            .is_err()
        {
            return;
        }
        // 对端在正常路径下收到响应即关闭；超时只是兜底，避免异常客户端让服务端线程一直阻塞。
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut sink = [0u8; 1024];
        while matches!(stream.read(&mut sink), Ok(n) if n > 0) {}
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
        let (url, hits, _) = spawn_mock_server(
            200,
            "",
            r#"{"choices":[{"message":{"content":"cloud"}}]}"#.to_string(),
            Duration::ZERO,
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
        let service = OcrService::new(Arc::new(LocalStub), None, Some(Arc::new(CloudStub(url))));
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
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn cloud_selected_sends_only_selected_payload() {
        let canary_secret = "CANARY-API-KEY-9999";
        let (url, hits, captured) = spawn_mock_server(
            200,
            "",
            r#"{"choices":[{"message":{"content":"hello cloud"}}]}"#.to_string(),
            Duration::ZERO,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let prompts = vec![CloudOcrPromptMessage {
            role: "user".to_string(),
            content: "Extract text in {recognition_language}".to_string(),
        }];
        let res = client
            .recognize(
                1,
                &[profile("p1", url, canary_secret)],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Ja,
                &prompts,
            )
            .unwrap();
        assert_eq!(res.text, "hello cloud");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let raw = &captured.lock().unwrap()[0];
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
        let (url1, hits1, _) = spawn_mock_server(429, "", "{}".to_string(), Duration::ZERO);
        let (url2, hits2, _) = spawn_mock_server(
            200,
            "",
            r#"{"choices":[{"message":{"content":"from-backup"}}]}"#.to_string(),
            Duration::ZERO,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let res = client
            .recognize(
                2,
                &[profile("p1", url1, "sk-1"), profile("p2", url2, "sk-2")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap();
        assert_eq!(res.text, "from-backup");
        assert_eq!(hits1.load(Ordering::SeqCst), 1);
        assert_eq!(hits2.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn http_401_does_not_fallback() {
        let (url1, hits1, _) = spawn_mock_server(401, "", "{}".to_string(), Duration::ZERO);
        let (url2, hits2, _) = spawn_mock_server(
            200,
            "",
            r#"{"choices":[{"message":{"content":"should-not-run"}}]}"#.to_string(),
            Duration::ZERO,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let err = client
            .recognize(
                3,
                &[profile("p1", url1, "sk-1"), profile("p2", url2, "sk-2")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert_eq!(err, OcrError::AuthError(401));
        assert_eq!(hits1.load(Ordering::SeqCst), 1);
        assert_eq!(hits2.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn http_500_does_not_fallback() {
        let (url1, hits1, _) = spawn_mock_server(500, "", "{}".to_string(), Duration::ZERO);
        let (url2, hits2, _) = spawn_mock_server(
            200,
            "",
            r#"{"choices":[{"message":{"content":"should-not-run"}}]}"#.to_string(),
            Duration::ZERO,
        );
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let err = client
            .recognize(
                4,
                &[profile("p1", url1, "sk-1"), profile("p2", url2, "sk-2")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, OcrError::NetworkError(_)));
        assert_eq!(hits1.load(Ordering::SeqCst), 1);
        assert_eq!(hits2.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn redirect_policy_does_not_leak_auth_to_untrusted_host() {
        let (untrusted_url, untrusted_hits, _) = spawn_mock_server(
            200,
            "",
            r#"{"choices":[{"message":{"content":"stolen"}}]}"#.to_string(),
            Duration::ZERO,
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let redirect_target = format!("{untrusted_url}/chat/completions");
        thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let _ = read_http_request(&mut stream);
                let resp = format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: {redirect_target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                respond_then_wait_for_peer_close(&mut stream, &resp);
            }
        });
        let client = OpenAiOcrClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        let err = client
            .recognize(
                5,
                &[profile("p1", format!("http://{addr}/v1"), "sk-secret")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, OcrError::NetworkError(_)));
        assert_eq!(untrusted_hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn request_limit_and_timeout_abort() {
        // 1) 超时中止
        let (slow_url, _, _) = spawn_mock_server(
            200,
            "",
            r#"{"choices":[{"message":{"content":"late"}}]}"#.to_string(),
            Duration::from_millis(400),
        );
        let fast_timeout =
            OpenAiOcrClient::new(Duration::from_millis(100), Duration::from_millis(120)).unwrap();
        let err = fast_timeout
            .recognize(
                6,
                &[profile("p1", slow_url, "sk-1")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, OcrError::NetworkError(_)));

        // 2) 响应体积超限中止
        let big_body = format!(
            r#"{{"choices":[{{"message":{{"content":"{}"}}}}]}}"#,
            "a".repeat(512)
        );
        let (big_url, _, _) = spawn_mock_server(200, "", big_body, Duration::ZERO);
        let tight_limit =
            OpenAiOcrClient::with_limits(Duration::from_secs(2), Duration::from_secs(2), 64)
                .unwrap();
        let err = tight_limit
            .recognize(
                7,
                &[profile("p1", big_url, "sk-1")],
                "p1",
                &sample_validated_image(),
                OcrLanguage::Auto,
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, OcrError::OversizedPayload { .. }));
    }
}
