//! 本地 OCR 引擎：PaddleOCR 行级结果后处理与（Windows）进程内推理管线。

pub mod idle_cache;
#[cfg(target_os = "windows")]
pub mod paddle;
pub mod paddle_lines;
pub mod paths;
