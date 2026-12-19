//! OCR 模型与可执行路径解析、相对路径校验与越界防护。

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::installer::manifest::InstallError;
use crate::types::{OcrError, OcrTargetMatrix};

/// 严格校验相对路径：禁止空串、绝对路径、盘符前缀、父目录 `..` 与空字节。
pub fn validate_relative_path(raw: &str) -> Result<(), InstallError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(InstallError::UnsafePath(raw.to_string()));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(InstallError::UnsafePath(raw.to_string()));
    }
    // 禁止 Windows 盘符绝对/相对路径（如 C:\foo 或 C:foo）
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(InstallError::UnsafePath(raw.to_string()));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(InstallError::UnsafePath(raw.to_string()));
    }
    let mut has_normal = false;
    for comp in path.components() {
        match comp {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(InstallError::UnsafePath(raw.to_string()));
            }
        }
    }
    if !has_normal {
        return Err(InstallError::UnsafePath(raw.to_string()));
    }
    Ok(())
}

/// 校验已存在文件路径在规范化后严格位于某个白名单根目录之内（防止 `..` 与符号链接逃逸，兼容 Windows `\\?\`）。
pub fn canonicalize_within_roots(
    candidate: &Path,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, OcrError> {
    if candidate.as_os_str().is_empty() {
        return Err(OcrError::EmptySource);
    }
    if !candidate.exists() {
        return Err(OcrError::MissingFile);
    }
    let canonical_target = candidate
        .canonicalize()
        .map_err(|_| OcrError::MissingFile)?;
    if !canonical_target.is_file() {
        return Err(OcrError::InvalidPath("目标不是普通文件".to_string()));
    }

    for root in allowed_roots {
        if let Ok(canonical_root) = root.canonicalize() {
            if canonical_target.starts_with(&canonical_root) {
                return Ok(canonical_target);
            }
        }
    }

    Err(OcrError::PathEscape)
}

/// 校验目标落点路径（可能尚未存在）位于根目录之内。
pub fn ensure_target_within_root(root: &Path, target: &Path) -> Result<PathBuf, InstallError> {
    let canonical_root = root
        .canonicalize()
        .or_else(|_| {
            fs::create_dir_all(root)?;
            root.canonicalize()
        })
        .map_err(|e| InstallError::Io(e.to_string()))?;

    let resolved = if target.exists() {
        target
            .canonicalize()
            .map_err(|e| InstallError::Io(e.to_string()))?
    } else {
        let parent = target
            .parent()
            .ok_or_else(|| InstallError::UnsafePath(target.display().to_string()))?;
        let canonical_parent = parent
            .canonicalize()
            .or_else(|_| {
                fs::create_dir_all(parent)?;
                parent.canonicalize()
            })
            .map_err(|e| InstallError::Io(e.to_string()))?;
        let file_name = target
            .file_name()
            .ok_or_else(|| InstallError::UnsafePath(target.display().to_string()))?;
        canonical_parent.join(file_name)
    };

    if resolved.starts_with(&canonical_root) {
        Ok(resolved)
    } else {
        Err(InstallError::UnsafePath(target.display().to_string()))
    }
}

/// 解析独立 mOCR sidecar 可执行文件：仅允许当前平台对应的 target-triple 文件名，且必须在 `bin_dir` 内。
pub fn resolve_sidecar_executable(
    bin_dir: &Path,
    os: &str,
    arch: &str,
) -> Result<PathBuf, InstallError> {
    let filename = OcrTargetMatrix::mocr_sidecar_triple(os, arch)
        .ok_or_else(|| InstallError::UnknownTarget(format!("{os}-{arch}")))?;
    validate_relative_path(filename)?;
    let candidate = bin_dir.join(filename);
    ensure_target_within_root(bin_dir, &candidate)
}
