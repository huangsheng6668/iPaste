//! Model selection, pixel preparation and greedy decoding shared with the ONNX process.
pub const IMAGE_SIZE: u32 = 224;
/// 词表前 5 个 special token（[PAD][UNK][CLS][SEP][MASK]），decode 时剔除。
pub const SPECIAL_TOKEN_IDS: &[i64] = &[0, 1, 2, 3, 4];
/// 读图 → RGB → 224² 双线性 → (x-0.5)/0.5 → NCHW f32。
pub fn preprocess(image_path: &str) -> Result<Vec<f32>, String> {
    let image = image::open(image_path)
        .map_err(|error| format!("open image: {error}"))?
        .to_rgb8();
    let resized = image::imageops::resize(
        &image,
        IMAGE_SIZE,
        IMAGE_SIZE,
        image::imageops::FilterType::Triangle,
    );
    let mut pixel_values = Vec::with_capacity((IMAGE_SIZE * IMAGE_SIZE * 3) as usize);
    for channel in 0..3 {
        for y in 0..IMAGE_SIZE {
            for x in 0..IMAGE_SIZE {
                let value = f32::from(resized.get_pixel(x, y)[channel]);
                pixel_values.push((value / 255.0 - 0.5) / 0.5);
            }
        }
    }
    Ok(pixel_values)
}

pub fn decode_tokens(tokens: &[i64], vocab: &[String]) -> String {
    tokens
        .iter()
        .filter(|token| !SPECIAL_TOKEN_IDS.contains(token))
        .filter_map(|token| vocab.get(*token as usize))
        .cloned()
        .collect::<String>()
        .replace(' ', "")
        .trim()
        .to_string()
}

/// A long-lived process can be asked to change model directories. A failed
/// replacement must return its error and must never run the previous model.
pub struct ModelCache<T>(Option<(String, T)>);

impl<T> Default for ModelCache<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> ModelCache<T> {
    pub fn get_or_load(
        &mut self,
        dir: &str,
        load: impl FnOnce(&str) -> Result<T, String>,
    ) -> Result<&mut T, String> {
        if dir.trim().is_empty() {
            return Err("missing models dir".into());
        }
        if self.0.as_ref().is_none_or(|(key, _)| key != dir) {
            let engine = load(dir)?;
            self.0 = Some((dir.to_owned(), engine));
        }
        Ok(&mut self.0.as_mut().expect("model was loaded").1)
    }
}

/// Pick the final decoder row. Invalid model outputs must not panic the process.
pub fn next_token(shape: &[i64], logits: &[f32]) -> Result<i64, String> {
    let width = shape
        .last()
        .and_then(|&n| usize::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or("invalid logits shape")?;
    let elements = shape.iter().try_fold(1usize, |count, &n| {
        count.checked_mul(usize::try_from(n).ok()?)
    });
    if elements != Some(logits.len()) || logits.len() < width {
        return Err("logits size mismatch".into());
    }
    let row = &logits[logits.len() - width..];
    if row.iter().any(|x| x.is_nan()) {
        return Err("invalid logits".into());
    }
    row.iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| i as i64)
        .ok_or_else(|| "empty logits".into())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_tokens_skips_specials_and_spaces() {
        let mut vocab: Vec<String> = (0..8).map(|i| format!("tok{i}")).collect();
        vocab[2] = "[CLS]".to_string();
        vocab[3] = "[SEP]".to_string();
        vocab[5] = "  ".to_string();
        vocab[6] = "こ".to_string();
        vocab[7] = "ん".to_string();
        assert_eq!(decode_tokens(&[2, 6, 5, 7, 3], &vocab), "こん");
    }

    #[test]
    fn preprocess_shapes_are_nchw() {
        let path = std::env::temp_dir().join("mocr-engine-preprocess-test.png");
        image::RgbImage::from_pixel(64, 64, image::Rgb([255, 128, 0]))
            .save(&path)
            .unwrap();
        let values = preprocess(path.to_str().unwrap()).unwrap();
        assert_eq!(values.len(), 224 * 224 * 3);
        assert!((values[0] - 1.0).abs() < 1e-6, "R=255 → +1.0");
        assert!((values[224 * 224] - (128.0 / 255.0 - 0.5) / 0.5).abs() < 1e-4);
        assert!((values[2 * 224 * 224] + 1.0).abs() < 1e-6, "B=0 → -1.0");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn model_switch_reuses_only_the_matching_directory() {
        let mut cache = ModelCache::default();
        assert_eq!(*cache.get_or_load("a", |_| Ok(1)).unwrap(), 1);
        assert_eq!(
            *cache
                .get_or_load("a", |_| panic!("unnecessary reload"))
                .unwrap(),
            1
        );
        assert!(cache
            .get_or_load("b", |_| Err("load failed".into()))
            .is_err());
        assert!(cache
            .get_or_load("", |_| panic!("empty directory"))
            .is_err());
        assert_eq!(*cache.get_or_load("b", |_| Ok(2)).unwrap(), 2);
        assert_eq!(*cache.get_or_load("a", |_| Ok(3)).unwrap(), 3);
    }

    #[test]
    fn invalid_logits_do_not_kill_the_next_request() {
        for shape in [&[][..], &[0], &[-1], &[2, 2], &[i64::MAX, 3]] {
            assert!(next_token(shape, &[0.]).is_err());
        }
        assert!(next_token(&[1], &[f32::NAN]).is_err());
        assert_eq!(
            next_token(&[1, 2, 3], &[9., 0., 1., 0., 2., 1.]).unwrap(),
            1
        );
    }
}
