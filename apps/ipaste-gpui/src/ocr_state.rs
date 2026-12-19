//! 原生 GPUI OCR 状态机（世代门控、窗口关闭/取消屏蔽写剪贴板、缩放失效词框保留文本）。

use ipaste_ocr::types::{OcrEngineId, OcrLanguage, OcrResult, OcrWord};

#[derive(Debug, Clone, PartialEq)]
pub struct OcrUiState {
    pub window_open: bool,
    pub generation: u64,
    pub item_id: Option<String>,
    pub selected_engine: OcrEngineId,
    pub selected_language: OcrLanguage,
    pub recognizing: bool,
    pub collapsed: bool,
    pub text: String,
    pub words: Vec<OcrWord>,
    pub token_geometry_valid: bool,
    pub error: Option<String>,
    pub cloud_configured: bool,
    pub auto_copy_on_complete: bool,
    pub last_clipboard_write: Option<String>,
    pub selection_range: Option<(usize, usize)>,
}

impl Default for OcrUiState {
    fn default() -> Self {
        Self {
            window_open: false,
            generation: 0,
            item_id: None,
            selected_engine: OcrEngineId::Local,
            selected_language: OcrLanguage::Auto,
            recognizing: false,
            collapsed: false,
            text: String::new(),
            words: Vec::new(),
            token_geometry_valid: false,
            error: None,
            cloud_configured: false,
            auto_copy_on_complete: true,
            last_clipboard_write: None,
            selection_range: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OcrUiEvent {
    OpenForImage { item_id: String },
    CloseWindow,
    SelectEngine(OcrEngineId),
    SelectLanguage(OcrLanguage),
    CancelRecognition,
    RecognitionCompleted(OcrResult),
    ImageZoomOrResize,
    ToggleCollapse,
    SetSelection(Option<(usize, usize)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrUiEffect {
    StartRecognition {
        generation: u64,
        item_id: String,
        engine: OcrEngineId,
        language: OcrLanguage,
    },
    CancelJob {
        generation: u64,
    },
    WriteClipboard(String),
}

pub fn reduce_ocr_ui(state: &mut OcrUiState, event: OcrUiEvent) -> Vec<OcrUiEffect> {
    let mut effects = Vec::new();
    match event {
        OcrUiEvent::OpenForImage { item_id } => {
            if state.recognizing {
                effects.push(OcrUiEffect::CancelJob {
                    generation: state.generation,
                });
            }
            state.window_open = true;
            state.generation = state.generation.saturating_add(1);
            state.item_id = Some(item_id.clone());
            state.recognizing = true;
            state.error = None;
            state.text.clear();
            state.words.clear();
            state.token_geometry_valid = false;
            state.selection_range = None;
            effects.push(OcrUiEffect::StartRecognition {
                generation: state.generation,
                item_id,
                engine: state.selected_engine,
                language: state.selected_language,
            });
        }
        OcrUiEvent::CloseWindow => {
            if state.recognizing {
                effects.push(OcrUiEffect::CancelJob {
                    generation: state.generation,
                });
            }
            state.window_open = false;
            state.recognizing = false;
            state.generation = state.generation.saturating_add(1);
        }
        OcrUiEvent::SelectEngine(engine) => {
            if state.selected_engine == engine {
                return effects;
            }
            if state.recognizing {
                effects.push(OcrUiEffect::CancelJob {
                    generation: state.generation,
                });
            }
            state.selected_engine = engine;
            if state.window_open {
                if let Some(item_id) = state.item_id.clone() {
                    state.generation = state.generation.saturating_add(1);
                    state.recognizing = true;
                    state.error = None;
                    effects.push(OcrUiEffect::StartRecognition {
                        generation: state.generation,
                        item_id,
                        engine,
                        language: state.selected_language,
                    });
                }
            }
        }
        OcrUiEvent::SelectLanguage(language) => {
            if state.selected_language == language {
                return effects;
            }
            if state.recognizing {
                effects.push(OcrUiEffect::CancelJob {
                    generation: state.generation,
                });
            }
            state.selected_language = language;
            if state.window_open {
                if let Some(item_id) = state.item_id.clone() {
                    state.generation = state.generation.saturating_add(1);
                    state.recognizing = true;
                    state.error = None;
                    effects.push(OcrUiEffect::StartRecognition {
                        generation: state.generation,
                        item_id,
                        engine: state.selected_engine,
                        language,
                    });
                }
            }
        }
        OcrUiEvent::CancelRecognition => {
            if state.recognizing {
                effects.push(OcrUiEffect::CancelJob {
                    generation: state.generation,
                });
            }
            state.recognizing = false;
            state.generation = state.generation.saturating_add(1);
        }
        OcrUiEvent::RecognitionCompleted(result) => {
            if !state.window_open || result.generation != state.generation {
                return effects;
            }
            state.recognizing = false;
            if let Some(err) = result.error {
                state.error = Some(err.to_string());
                return effects;
            }
            state.error = None;
            state.text = result.text.clone();
            state.words = result.words;
            state.token_geometry_valid = !state.words.is_empty();
            if state.auto_copy_on_complete && !result.text.is_empty() {
                state.last_clipboard_write = Some(result.text.clone());
                effects.push(OcrUiEffect::WriteClipboard(result.text));
            }
        }
        OcrUiEvent::ImageZoomOrResize => {
            // 缩放或尺寸变化仅使词框几何失效，绝不丢失已识别文本
            state.token_geometry_valid = false;
        }
        OcrUiEvent::ToggleCollapse => {
            state.collapsed = !state.collapsed;
        }
        OcrUiEvent::SetSelection(range) => {
            state.selection_range = range;
        }
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_result(generation: u64, engine_id: OcrEngineId, text: &str) -> OcrResult {
        OcrResult {
            generation,
            text: text.to_string(),
            detected_languages: vec!["auto".to_string()],
            engine_id,
            words: vec![OcrWord {
                text: text.to_string(),
                left: 0.1,
                top: 0.1,
                width: 0.4,
                height: 0.1,
                confidence: 98.0,
                line_index: 0,
                word_index: 0,
            }],
            error: None,
        }
    }

    #[test]
    fn old_result_after_image_change_is_ignored() {
        let mut state = OcrUiState::default();
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::OpenForImage {
                item_id: "img-1".to_string(),
            },
        );
        let g1 = state.generation;
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::OpenForImage {
                item_id: "img-2".to_string(),
            },
        );
        let effects = reduce_ocr_ui(
            &mut state,
            OcrUiEvent::RecognitionCompleted(ok_result(g1, OcrEngineId::Local, "stale")),
        );
        assert!(effects.is_empty());
        assert!(state.text.is_empty());
        assert!(state.last_clipboard_write.is_none());
    }

    #[test]
    fn closed_result_window_ignores_completion() {
        let mut state = OcrUiState::default();
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::OpenForImage {
                item_id: "img-1".to_string(),
            },
        );
        let g1 = state.generation;
        reduce_ocr_ui(&mut state, OcrUiEvent::CloseWindow);
        let effects = reduce_ocr_ui(
            &mut state,
            OcrUiEvent::RecognitionCompleted(ok_result(g1, OcrEngineId::Local, "late")),
        );
        assert!(effects.is_empty());
        assert!(state.text.is_empty());
        assert!(state.last_clipboard_write.is_none());
    }

    #[test]
    fn language_change_reruns_selected_engine() {
        let mut state = OcrUiState::default();
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::OpenForImage {
                item_id: "img-1".to_string(),
            },
        );
        let effects = reduce_ocr_ui(&mut state, OcrUiEvent::SelectLanguage(OcrLanguage::Ja));
        assert!(effects.iter().any(|e| matches!(
            e,
            OcrUiEffect::StartRecognition {
                engine: OcrEngineId::Local,
                language: OcrLanguage::Ja,
                ..
            }
        )));
    }

    #[test]
    fn switch_engine_reruns_without_resetting_selection() {
        let mut state = OcrUiState::default();
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::OpenForImage {
                item_id: "img-1".to_string(),
            },
        );
        reduce_ocr_ui(&mut state, OcrUiEvent::SetSelection(Some((2, 8))));
        let effects = reduce_ocr_ui(&mut state, OcrUiEvent::SelectEngine(OcrEngineId::Manga));
        assert_eq!(state.selection_range, Some((2, 8)));
        assert!(effects.iter().any(|e| matches!(
            e,
            OcrUiEffect::StartRecognition {
                engine: OcrEngineId::Manga,
                ..
            }
        )));
    }

    #[test]
    fn cancelled_recognition_does_not_write_clipboard() {
        let mut state = OcrUiState::default();
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::OpenForImage {
                item_id: "img-1".to_string(),
            },
        );
        let g1 = state.generation;
        let cancel_effects = reduce_ocr_ui(&mut state, OcrUiEvent::CancelRecognition);
        assert!(cancel_effects
            .iter()
            .any(|e| matches!(e, OcrUiEffect::CancelJob { generation } if *generation == g1)));

        let late_effects = reduce_ocr_ui(
            &mut state,
            OcrUiEvent::RecognitionCompleted(ok_result(g1, OcrEngineId::Local, "cancelled")),
        );
        assert!(late_effects.is_empty());
        assert!(state.last_clipboard_write.is_none());
    }

    #[test]
    fn image_resize_invalidates_token_geometry_without_losing_text() {
        let mut state = OcrUiState::default();
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::OpenForImage {
                item_id: "img-1".to_string(),
            },
        );
        let g = state.generation;
        reduce_ocr_ui(
            &mut state,
            OcrUiEvent::RecognitionCompleted(ok_result(g, OcrEngineId::Local, "Hello OCR")),
        );
        assert!(state.token_geometry_valid);
        assert_eq!(state.text, "Hello OCR");

        reduce_ocr_ui(&mut state, OcrUiEvent::ImageZoomOrResize);
        assert!(!state.token_geometry_valid);
        assert_eq!(state.text, "Hello OCR");
    }
}
