//! `ipaste-ocr`：与 UI/Tauri 解耦的 OCR 契约、世代隔离调度、输入边界校验、模型清单安装器与显式云 OCR 客户端。

pub mod dispatch;
pub mod engine;
pub mod installer;
pub mod openai;
pub mod tokens;
pub mod types;
