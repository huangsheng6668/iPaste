//! PaddleOCR 模型目录布局：`ocr/paddle/{fast|best}/{det.mnn|rec.mnn|ppocr_keys_v5.txt}`。
//! 纯路径计算，不创建目录、不写文件；安装器负责落盘。

use std::path::{Path, PathBuf};

use ipaste_core::model::OcrMode;

use crate::installer::manifest::InstallError;
use crate::installer::paths::validate_relative_path;

/// 本地 Paddle 引擎标识（与 `OcrEngineId::Local` 对应的外部字符串名）。
pub const PADDLE_ENGINE_ID: &str = "paddle";
/// OCR 根目录下的 Paddle 模型子目录名。
pub const PADDLE_MODEL_DIR: &str = "paddle";
/// PP-OCRv5 字符表文件名（det/rec 模型共用）。
pub const PADDLE_CHARSET_FILE: &str = "ppocr_keys_v5.txt";

/// 单个 OCR 模式（fast/best）的三个模型文件路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaddleModelPaths {
    pub det: PathBuf,
    pub rec: PathBuf,
    pub charset: PathBuf,
}

/// 返回 `ocr_root` 下的模式目录布局：`ocr/paddle/{mode}/det.mnn | rec.mnn | ppocr_keys_v5.txt`。
/// 相对目录先过 `validate_relative_path`，非法值返回 `InstallError::UnsafePath`。
pub fn paddle_model_paths_under(
    ocr_root: &Path,
    mode: OcrMode,
) -> Result<PaddleModelPaths, InstallError> {
    let mode_dir_relative = format!("{PADDLE_MODEL_DIR}/{}", mode.as_db_str());
    validate_relative_path(&mode_dir_relative)?;
    let mode_dir = ocr_root.join(mode_dir_relative);
    Ok(PaddleModelPaths {
        det: mode_dir.join("det.mnn"),
        rec: mode_dir.join("rec.mnn"),
        charset: mode_dir.join(PADDLE_CHARSET_FILE),
    })
}

/// 三个模型文件是否齐全（必须是普通文件，目录名伪装的不算）。
pub fn paddle_models_installed(ocr_root: &Path, mode: OcrMode) -> bool {
    let Ok(paths) = paddle_model_paths_under(ocr_root, mode) else {
        return false;
    };
    paths.det.is_file() && paths.rec.is_file() && paths.charset.is_file()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use ipaste_core::model::OcrMode;

    use super::*;

    #[test]
    fn fast_and_best_have_independent_layouts() {
        let root = Path::new("/ipaste-data/ocr");
        let fast = paddle_model_paths_under(root, OcrMode::Fast).unwrap();
        let best = paddle_model_paths_under(root, OcrMode::Best).unwrap();

        assert_ne!(fast.det, best.det);
        assert!(fast.det.ends_with("paddle/fast/det.mnn"));
        assert!(best.det.ends_with("paddle/best/det.mnn"));
        assert!(fast.rec.ends_with("paddle/fast/rec.mnn"));
        assert!(best.rec.ends_with("paddle/best/rec.mnn"));
        assert!(fast.charset.ends_with(PADDLE_CHARSET_FILE));
        assert_eq!(fast.charset.parent(), fast.det.parent());
        assert_eq!(best.charset.parent(), best.rec.parent());
    }

    #[test]
    fn missing_models_report_not_installed() {
        let root = tempfile::tempdir().unwrap();
        assert!(!paddle_models_installed(root.path(), OcrMode::Fast));

        // 缺任一文件都算未安装
        let paths = paddle_model_paths_under(root.path(), OcrMode::Fast).unwrap();
        fs::create_dir_all(paths.det.parent().unwrap()).unwrap();
        fs::write(&paths.det, b"det").unwrap();
        fs::write(&paths.rec, b"rec").unwrap();
        assert!(!paddle_models_installed(root.path(), OcrMode::Fast));

        fs::write(&paths.charset, b"charset").unwrap();
        assert!(paddle_models_installed(root.path(), OcrMode::Fast));
        assert!(!paddle_models_installed(root.path(), OcrMode::Best));
    }
}
