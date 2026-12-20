//! 设置窗口 OCR 识别页签（展示脱敏配置状态，绝不渲染任何明文 API Key）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::{AppSettings, Language, OcrEngine, OcrMode};

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::views::settings::general::{
    mono_pill, section_header, setting_row, settings_card, status_pill,
};

pub fn render_ocr_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);
    let engine_label = match settings.ocr_engine {
        OcrEngine::Local => {
            if zh {
                "本地引擎（Vision / PaddleOCR）"
            } else {
                "Local (Vision / PaddleOCR)"
            }
        }
        OcrEngine::Manga => "Manga-OCR (mocr_engine)",
        OcrEngine::Openai => {
            if zh {
                "OpenAI 兼容接口"
            } else {
                "OpenAI Compatible"
            }
        }
    };
    let mode_label = match settings.ocr_mode {
        OcrMode::Fast => {
            if zh {
                "快速模式"
            } else {
                "Fast"
            }
        }
        OcrMode::Best => {
            if zh {
                "精确模式"
            } else {
                "Best"
            }
        }
    };
    let cloud_desc = if settings.cloud_ocr.configured {
        if zh {
            format!(
                "已保存 {} 个端点配置、{} 条 Prompt（密钥已安全托管于系统凭据库）",
                settings.cloud_ocr.openai_profiles.len(),
                settings.cloud_ocr.custom_prompts.len()
            )
        } else {
            format!(
                "{} profiles, {} prompts saved (keys stored in OS keyring)",
                settings.cloud_ocr.openai_profiles.len(),
                settings.cloud_ocr.custom_prompts.len()
            )
        }
    } else if zh {
        "未配置云端接口，默认仅使用本机离线识别".to_string()
    } else {
        "Not configured — local offline OCR only".to_string()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_ocr,
            if zh {
                "支持系统本地、漫画专用 ONNX Sidecar 与 OpenAI 兼容多端点识别"
            } else {
                "Local system OCR, Manga-OCR sidecar, and OpenAI-compatible endpoints"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(setting_row(
                    if zh {
                        "默认识别引擎"
                    } else {
                        "Default Engine"
                    },
                    if zh {
                        "截图与图片查看器默认调用的 OCR 管线"
                    } else {
                        "Primary engine used for screenshot and image OCR"
                    },
                    mono_pill(engine_label, theme),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh {
                        "本地识别精度"
                    } else {
                        "Local Precision"
                    },
                    if zh {
                        "快速模式响应更快，精确模式复杂排版准确率更高"
                    } else {
                        "Balance recognition speed vs accuracy on local engine"
                    },
                    mono_pill(mode_label, theme),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh {
                        "云端 OpenAI 端点"
                    } else {
                        "Cloud OCR Endpoint"
                    },
                    &cloud_desc,
                    status_pill(
                        if settings.cloud_ocr.configured {
                            if zh {
                                "已配置"
                            } else {
                                "Configured"
                            }
                        } else if zh {
                            "未配置"
                        } else {
                            "Local Only"
                        },
                        settings.cloud_ocr.configured,
                        theme,
                    ),
                    false,
                    theme,
                )),
        )
}
