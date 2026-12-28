//! OCR 输入边界校验（防路径逃逸/解压炸弹/畸形文件头）与支持暂存、失败回滚的模型安装器。

pub mod manifest;
pub mod paths;
pub mod source;

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::ImageFormat;
use sha2::{Digest, Sha256};

use crate::installer::manifest::{
    validate_model_manifest, InstallError, ModelManifest, ModelManifestFile,
};
use crate::installer::paths::{
    canonicalize_within_roots, ensure_target_within_root, validate_relative_path,
};
use crate::types::{OcrError, OcrSource};

/// OCR 图像输入硬上限（防超大原始字节与解压炸弹）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLimits {
    pub max_raw_bytes: usize,
    pub max_width: u32,
    pub max_height: u32,
    pub max_pixels: u64,
}

impl Default for ImageLimits {
    fn default() -> Self {
        Self {
            max_raw_bytes: 20 * 1024 * 1024,
            max_width: 16_384,
            max_height: 16_384,
            max_pixels: 64_000_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedImage {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
}

fn mime_for_format(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::WebP => Some("image/webp"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::Ico => Some("image/x-icon"),
        _ => None,
    }
}

/// 校验 OCR 输入图像：先验证缩放系数、白名单根路径、原始体积，再在不完整解码的前提下校验魔数与尺寸上限。
pub fn validate_image_source(
    source: OcrSource,
    allowed_roots: &[PathBuf],
    scale_factor: f64,
    limits: ImageLimits,
) -> Result<ValidatedImage, OcrError> {
    if !scale_factor.is_finite() || scale_factor <= 0.0 || scale_factor > 16.0 {
        return Err(OcrError::InvalidScale);
    }

    let (bytes, declared_mime) = match source {
        OcrSource::ImagePath { canonical_path } => {
            let resolved = canonicalize_within_roots(&canonical_path, allowed_roots)?;
            let meta = fs::metadata(&resolved).map_err(|_| OcrError::MissingFile)?;
            if meta.len() == 0 {
                return Err(OcrError::EmptySource);
            }
            if meta.len() as usize > limits.max_raw_bytes {
                return Err(OcrError::OversizedPayload {
                    actual: meta.len() as usize,
                    limit: limits.max_raw_bytes,
                });
            }
            let bytes = fs::read(&resolved).map_err(|_| OcrError::MissingFile)?;
            (bytes, None)
        }
        OcrSource::OwnedImageBytes { bytes, mime } => {
            if bytes.is_empty() {
                return Err(OcrError::EmptySource);
            }
            if bytes.len() > limits.max_raw_bytes {
                return Err(OcrError::OversizedPayload {
                    actual: bytes.len(),
                    limit: limits.max_raw_bytes,
                });
            }
            (bytes, Some(mime))
        }
    };

    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|_| OcrError::InvalidImageFormat)?;
    let format = reader.format().ok_or(OcrError::InvalidImageFormat)?;
    let detected_mime = mime_for_format(format).ok_or(OcrError::InvalidImageFormat)?;

    if let Some(ref declared) = declared_mime {
        let normalized = declared.trim().to_ascii_lowercase();
        let matches_declared = normalized == detected_mime
            || (normalized == "image/jpg" && detected_mime == "image/jpeg");
        if !normalized.is_empty() && !matches_declared {
            return Err(OcrError::InvalidImageFormat);
        }
    }

    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| OcrError::InvalidImageFormat)?;
    let pixels = (width as u64).saturating_mul(height as u64);
    if width == 0
        || height == 0
        || width > limits.max_width
        || height > limits.max_height
        || pixels > limits.max_pixels
    {
        return Err(OcrError::ExcessiveDimensions { width, height });
    }

    Ok(ValidatedImage {
        bytes,
        mime: detected_mime.to_string(),
        width,
        height,
        scale_factor,
    })
}

/// 可注入的模型文件获取端口（测试使用本地夹具，生产实现走 HTTPS 流式下载）。
pub trait ModelArtifactFetcher {
    fn fetch_file(&self, file: &ModelManifestFile) -> Result<Vec<u8>, InstallError>;

    fn check_cancelled(&self) -> Result<(), InstallError> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledModel {
    pub engine: String,
    pub version: String,
    pub target: String,
    pub installed_files: Vec<PathBuf>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// 先校验所有文件，再依次替换；提交期间失败则逆序回滚。
pub fn install_engine_models(
    install_root: &Path,
    expected_target: &str,
    manifest: &ModelManifest,
    fetcher: &dyn ModelArtifactFetcher,
) -> Result<InstalledModel, InstallError> {
    install_with_cache(install_root, expected_target, manifest, fetcher, None)
}

/// 清单缓存与权重在同一次提交中更新，避免重装中途失败后出现新旧文件混用。
fn install_with_cache(
    install_root: &Path,
    expected_target: &str,
    manifest: &ModelManifest,
    fetcher: &dyn ModelArtifactFetcher,
    cache: Option<(PathBuf, Vec<u8>)>,
) -> Result<InstalledModel, InstallError> {
    validate_model_manifest(manifest, expected_target)?;
    fetcher.check_cancelled()?;
    fs::create_dir_all(install_root).map_err(install_io)?;
    let staging = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(install_root)
        .map_err(install_io)?;
    let mut targets = Vec::with_capacity(manifest.files.len() + 1);
    let mut stage = |path: PathBuf, data: &[u8]| -> Result<(), InstallError> {
        let target = ensure_target_within_root(install_root, &path)?;
        if targets.contains(&target) {
            return Err(InstallError::UnsafePath(path.display().to_string()));
        }
        fs::write(staging.path().join(targets.len().to_string()), data).map_err(install_io)?;
        targets.push(target);
        Ok(())
    };
    for file in &manifest.files {
        fetcher.check_cancelled()?;
        validate_relative_path(&file.relative_path)?;
        let data = fetcher.fetch_file(file)?;
        fetcher.check_cancelled()?;
        if data.len() as u64 != file.size {
            return Err(InstallError::SizeMismatch {
                expected: file.size,
                actual: data.len() as u64,
            });
        }
        if !sha256_hex(&data).eq_ignore_ascii_case(&file.sha256) {
            return Err(InstallError::Sha256Mismatch(file.name.clone()));
        }
        fetcher.check_cancelled()?;
        stage(install_root.join(&file.relative_path), &data)?;
    }
    if let Some((path, content)) = cache {
        stage(path, &content)?;
    }
    // 提交开始后必须完成或回滚，不能在替换一半时响应取消。
    fetcher.check_cancelled()?;
    publish_staged_files(staging, &targets)?;
    targets.truncate(manifest.files.len());
    let installed_files = targets;
    Ok(InstalledModel {
        engine: manifest.engine.clone(),
        version: manifest.version.clone(),
        target: manifest.target.clone(),
        installed_files,
    })
}

fn install_io(error: std::io::Error) -> InstallError {
    InstallError::Io(error.to_string())
}

fn publish_staged_files(
    staging: tempfile::TempDir,
    targets: &[PathBuf],
) -> Result<(), InstallError> {
    let mut undo = Vec::with_capacity(targets.len());
    let commit = (|| -> std::io::Result<()> {
        for (i, target) in targets.iter().enumerate() {
            let backup = if target.try_exists()? {
                if !target.is_file() {
                    return Err(std::io::Error::other("模型文件路径不是普通文件"));
                }
                let old = staging.path().join(format!("old-{i}"));
                fs::rename(target, &old)?;
                Some(old)
            } else {
                None
            };
            undo.push((target, backup));
            fs::rename(staging.path().join(i.to_string()), target)?;
        }
        Ok(())
    })();
    if let Err(error) = commit {
        let mut rollback_failed = false;
        for (target, backup) in undo.into_iter().rev() {
            // rename 可直接替换普通文件；新建项可能尚未落盘。
            let result = match backup {
                Some(old) => fs::rename(old, target),
                None => fs::remove_file(target).or_else(|err| {
                    if err.kind() == std::io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(err)
                    }
                }),
            };
            rollback_failed |= result.is_err();
        }
        if rollback_failed {
            let saved = staging.keep();
            return Err(InstallError::Io(format!(
                "{error}，回滚未完成，备份保留在 {}",
                saved.display()
            )));
        }
        return Err(install_io(error));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use tempfile::tempdir;

    use super::*;
    use crate::installer::paths::resolve_sidecar_executable;

    fn tiny_png(width: u32, height: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 255, 255, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        buf
    }

    struct MapFetcher {
        files: HashMap<String, Result<Vec<u8>, InstallError>>,
    }

    impl ModelArtifactFetcher for MapFetcher {
        fn fetch_file(&self, file: &ModelManifestFile) -> Result<Vec<u8>, InstallError> {
            self.files
                .get(&file.name)
                .cloned()
                .unwrap_or_else(|| Err(InstallError::DownloadFailed("missing fixture".to_string())))
        }
    }

    fn sample_manifest(file_bytes: &[u8]) -> ModelManifest {
        ModelManifest {
            engine: "paddle".to_string(),
            version: "2.0.0".to_string(),
            target: "windows-x86_64".to_string(),
            base_url: "https://example.invalid/ocr/".to_string(),
            files: vec![ModelManifestFile {
                name: "det.mnn".to_string(),
                relative_path: "paddle/fast/det.mnn".to_string(),
                role: "det-model".to_string(),
                size: file_bytes.len() as u64,
                sha256: sha256_hex(file_bytes),
                archive: None,
            }],
        }
    }

    #[test]
    fn rejects_path_escape_and_symlink_escape() {
        let tmp = tempdir().unwrap();
        let allowed = tmp.path().join("clip-images");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&allowed).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let secret_img = outside.join("secret.png");
        fs::write(&secret_img, tiny_png(4, 4)).unwrap();

        // 1) 父目录逃逸
        let escaped = allowed.join("..").join("outside").join("secret.png");
        let err = validate_image_source(
            OcrSource::ImagePath {
                canonical_path: escaped,
            },
            std::slice::from_ref(&allowed),
            1.0,
            ImageLimits::default(),
        )
        .unwrap_err();
        assert_eq!(err, OcrError::PathEscape);

        // 2) 若当前环境支持创建符号链接，同时验证 symlink 逃逸
        let link_path = allowed.join("escape_link.png");
        #[cfg(unix)]
        let link_created = std::os::unix::fs::symlink(&secret_img, &link_path).is_ok();
        #[cfg(windows)]
        let link_created = std::os::windows::fs::symlink_file(&secret_img, &link_path).is_ok();
        if link_created {
            let err = validate_image_source(
                OcrSource::ImagePath {
                    canonical_path: link_path,
                },
                std::slice::from_ref(&allowed),
                1.0,
                ImageLimits::default(),
            )
            .unwrap_err();
            assert_eq!(err, OcrError::PathEscape);
        }
    }

    #[test]
    fn rejects_missing_file() {
        let tmp = tempdir().unwrap();
        let err = validate_image_source(
            OcrSource::ImagePath {
                canonical_path: tmp.path().join("does-not-exist.png"),
            },
            &[tmp.path().to_path_buf()],
            1.0,
            ImageLimits::default(),
        )
        .unwrap_err();
        assert_eq!(err, OcrError::MissingFile);
    }

    #[test]
    fn rejects_wrong_mime_or_header() {
        // 伪造文本头
        let err = validate_image_source(
            OcrSource::OwnedImageBytes {
                bytes: b"not an image at all".to_vec(),
                mime: "image/png".to_string(),
            },
            &[],
            1.0,
            ImageLimits::default(),
        )
        .unwrap_err();
        assert_eq!(err, OcrError::InvalidImageFormat);

        // PNG 字节却声明为 image/jpeg
        let err = validate_image_source(
            OcrSource::OwnedImageBytes {
                bytes: tiny_png(4, 4),
                mime: "image/jpeg".to_string(),
            },
            &[],
            1.0,
            ImageLimits::default(),
        )
        .unwrap_err();
        assert_eq!(err, OcrError::InvalidImageFormat);
    }

    #[test]
    fn rejects_oversized_raw_bytes() {
        let png = tiny_png(8, 8);
        let limits = ImageLimits {
            max_raw_bytes: 16,
            ..ImageLimits::default()
        };
        let err = validate_image_source(
            OcrSource::OwnedImageBytes {
                bytes: png,
                mime: "image/png".to_string(),
            },
            &[],
            1.0,
            limits,
        )
        .unwrap_err();
        assert!(matches!(err, OcrError::OversizedPayload { .. }));
    }

    #[test]
    fn rejects_excessive_decoded_dimensions() {
        let png = tiny_png(32, 32);
        let limits = ImageLimits {
            max_width: 16,
            max_height: 16,
            max_pixels: 256,
            ..ImageLimits::default()
        };
        let err = validate_image_source(
            OcrSource::OwnedImageBytes {
                bytes: png,
                mime: "image/png".to_string(),
            },
            &[],
            1.0,
            limits,
        )
        .unwrap_err();
        assert_eq!(
            err,
            OcrError::ExcessiveDimensions {
                width: 32,
                height: 32
            }
        );
    }

    #[test]
    fn rejects_nonfinite_or_zero_scale() {
        for bad_scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let err = validate_image_source(
                OcrSource::OwnedImageBytes {
                    bytes: tiny_png(4, 4),
                    mime: "image/png".to_string(),
                },
                &[],
                bad_scale,
                ImageLimits::default(),
            )
            .unwrap_err();
            assert_eq!(err, OcrError::InvalidScale);
        }
    }

    #[test]
    fn rejects_absolute_and_parent_relative_paths() {
        let mut manifest = sample_manifest(b"abc");
        manifest.files[0].relative_path = "../evil.mnn".to_string();
        assert!(matches!(
            validate_model_manifest(&manifest, "windows-x86_64"),
            Err(InstallError::UnsafePath(_))
        ));

        manifest.files[0].relative_path = "/etc/passwd".to_string();
        assert!(matches!(
            validate_model_manifest(&manifest, "windows-x86_64"),
            Err(InstallError::UnsafePath(_))
        ));

        manifest.files[0].relative_path = "C:\\Windows\\system32\\evil.dll".to_string();
        assert!(matches!(
            validate_model_manifest(&manifest, "windows-x86_64"),
            Err(InstallError::UnsafePath(_))
        ));
    }

    #[test]
    fn rejects_size_mismatch() {
        let tmp = tempdir().unwrap();
        let mut manifest = sample_manifest(b"expected-bytes");
        manifest.files[0].size = 999;
        let mut files = HashMap::new();
        files.insert("det.mnn".to_string(), Ok(b"expected-bytes".to_vec()));
        let fetcher = MapFetcher { files };
        let err =
            install_engine_models(tmp.path(), "windows-x86_64", &manifest, &fetcher).unwrap_err();
        assert!(matches!(err, InstallError::SizeMismatch { .. }));
    }

    #[test]
    fn rejects_sha256_mismatch() {
        let tmp = tempdir().unwrap();
        let manifest = sample_manifest(b"good-model-v2");
        let mut files = HashMap::new();
        files.insert("det.mnn".to_string(), Ok(b"tampered-data".to_vec()));
        let fetcher = MapFetcher { files };
        let err =
            install_engine_models(tmp.path(), "windows-x86_64", &manifest, &fetcher).unwrap_err();
        assert!(matches!(err, InstallError::Sha256Mismatch(_)));
    }

    #[test]
    fn rejects_unknown_target() {
        let mut manifest = sample_manifest(b"abc");
        manifest.target = "macos-x86_64".to_string();
        let err = validate_model_manifest(&manifest, "macos-x86_64").unwrap_err();
        assert!(matches!(err, InstallError::UnknownTarget(_)));
    }

    #[test]
    fn interrupted_install_keeps_previous_model() {
        let tmp = tempdir().unwrap();
        let old_bytes = b"previous-working-model";
        let target_file = tmp.path().join("paddle").join("fast").join("det.mnn");
        fs::create_dir_all(target_file.parent().unwrap()).unwrap();
        fs::write(&target_file, old_bytes).unwrap();

        let f1 = b"new-det-bytes";
        let f2 = b"new-rec-bytes";
        let manifest = ModelManifest {
            engine: "paddle".to_string(),
            version: "2.1.0".to_string(),
            target: "windows-x86_64".to_string(),
            base_url: "https://example.invalid/ocr/".to_string(),
            files: vec![
                ModelManifestFile {
                    name: "det.mnn".to_string(),
                    relative_path: "paddle/fast/det.mnn".to_string(),
                    role: "det-model".to_string(),
                    size: f1.len() as u64,
                    sha256: sha256_hex(f1),
                    archive: None,
                },
                ModelManifestFile {
                    name: "rec.mnn".to_string(),
                    relative_path: "paddle/fast/rec.mnn".to_string(),
                    role: "rec-model".to_string(),
                    size: f2.len() as u64,
                    sha256: sha256_hex(f2),
                    archive: None,
                },
            ],
        };

        let mut files = HashMap::new();
        files.insert("det.mnn".to_string(), Ok(f1.to_vec()));
        files.insert(
            "rec.mnn".to_string(),
            Err(InstallError::DownloadFailed(
                "network interrupted".to_string(),
            )),
        );
        let fetcher = MapFetcher { files };

        let err =
            install_engine_models(tmp.path(), "windows-x86_64", &manifest, &fetcher).unwrap_err();
        assert!(matches!(err, InstallError::DownloadFailed(_)));
        // 旧模型文件必须完好无损，staging 目录已清理
        assert_eq!(fs::read(&target_file).unwrap(), old_bytes);
        assert!(fs::read_dir(tmp.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".staging-")));
    }

    #[test]
    fn sidecar_path_resolves_only_to_target_triple_executable() {
        let tmp = tempdir().unwrap();
        let win = resolve_sidecar_executable(tmp.path(), "windows", "x86_64").unwrap();
        assert_eq!(
            win.file_name().and_then(|s| s.to_str()),
            Some("mocr_engine-x86_64-pc-windows-msvc.exe")
        );
        let mac = resolve_sidecar_executable(tmp.path(), "macos", "aarch64").unwrap();
        assert_eq!(
            mac.file_name().and_then(|s| s.to_str()),
            Some("mocr_engine-aarch64-apple-darwin")
        );
        assert!(resolve_sidecar_executable(tmp.path(), "macos", "x86_64").is_err());
    }
}
