//! PaddleOCR 行级结果的纯后处理：缩放还原、阅读顺序重排、行到词级框映射。
//! 全部函数平台无关、可脱离模型单测。

use crate::tokens::split_line_tokens;
use crate::types::OcrWord;

/// 单行识别结果的纯数据形态（映射逻辑可脱离模型单测）。
#[derive(Debug, Clone)]
pub struct PaddleLine {
    pub text: String,
    pub confidence: f64, // 0.0–1.0
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64, // 像素，轴对齐
}

/// 送入 PaddleOCR 前允许的最长边（超过则等比缩放，识别后按倒数系数还原坐标）。
pub const PADDLE_MAX_SIDE: u32 = 2560;

/// 最长边超过 `max_side` 时给出等比缩放后的尺寸与「还原到原图坐标」的倒数系数。
pub fn compute_resize_scale(width: u32, height: u32, max_side: u32) -> Option<(u32, u32, f64)> {
    let longest = width.max(height);
    if longest <= max_side || max_side == 0 {
        return None;
    }
    let scale = max_side as f64 / longest as f64;
    let new_w = ((width as f64 * scale).round() as u32).max(1);
    let new_h = ((height as f64 * scale).round() as u32).max(1);
    let inv_scale = width as f64 / new_w as f64;
    Some((new_w, new_h, inv_scale))
}

/// 把缩放图坐标系下的行框乘回原图坐标系。
pub fn scale_paddle_lines(lines: &mut [PaddleLine], inv_scale: f64) {
    for line in lines.iter_mut() {
        line.left *= inv_scale;
        line.top *= inv_scale;
        line.width *= inv_scale;
        line.height *= inv_scale;
    }
}

/// 行级结果 → 词级 `OcrWord`：
/// 每行 split_line_tokens 切词；
/// - 横向文本（height <= width）：token 按 char 数比例横向切分行框；
/// - 纵向文本（height > width）：token 按 char 数比例纵向切分行框；
/// lineIndex=行号, wordIndex=token 序号；
/// confidence 映射到 0–100。
pub fn paddle_lines_to_words(
    lines: &[PaddleLine],
    image_width: u32,
    image_height: u32,
) -> Vec<OcrWord> {
    let image_width = image_width as f64;
    let image_height = image_height as f64;
    let mut words = Vec::new();

    for (line_index, line) in lines.iter().enumerate() {
        let tokens = split_line_tokens(&line.text);
        if tokens.is_empty() {
            // 空白行既无 token，也避免下行 0 char 除零
            continue;
        }

        let char_count = line.text.chars().count() as f64;
        let is_vertical = line.height > line.width;

        if is_vertical {
            let unit = line.height / char_count;
            for (word_index, token) in tokens.iter().enumerate() {
                let left = line.left.clamp(0.0, image_width);
                let width = line.width.max(1.0).min((image_width - left).max(1.0));
                let top = (line.top + token.char_start as f64 * unit).clamp(0.0, image_height);
                let height = (token.char_len as f64 * unit)
                    .max(1.0)
                    .min((image_height - top).max(1.0));

                words.push(OcrWord {
                    text: token.text.clone(),
                    left,
                    top,
                    width,
                    height,
                    confidence: (line.confidence * 100.0).clamp(0.0, 100.0),
                    line_index: line_index as i64,
                    word_index: word_index as i64,
                });
            }
        } else {
            // 比例切分：unit = 行宽 / 行 char 总数（token 含空白间隔，均摊到每 char）
            let unit = line.width / char_count;
            for (word_index, token) in tokens.iter().enumerate() {
                let left = (line.left + token.char_start as f64 * unit).clamp(0.0, image_width);
                let width = (token.char_len as f64 * unit)
                    .max(1.0)
                    .min((image_width - left).max(1.0));
                let top = line.top.clamp(0.0, image_height);
                let height = line.height.max(1.0).min((image_height - top).max(1.0));

                words.push(OcrWord {
                    text: token.text.clone(),
                    left,
                    top,
                    width,
                    height,
                    confidence: (line.confidence * 100.0).clamp(0.0, 100.0),
                    line_index: line_index as i64,
                    word_index: word_index as i64,
                });
            }
        }
    }

    words
}

/// 智能重排行级结果：
/// - 竖排为主（或 Manga 模式）：按 X 轴从右向左（递减）分列，列内按 Y 轴从上往下（递增）排序；
/// - 横排为主：按 Y 轴从上往下（递增）分行，行内按 X 轴从左向右（递增）排序。
pub fn sort_paddle_lines(lines: Vec<PaddleLine>, is_manga: bool) -> Vec<PaddleLine> {
    if lines.len() <= 1 {
        return lines;
    }

    let vertical_count = lines.iter().filter(|l| l.height > l.width).count();
    let is_mostly_vertical = is_manga || (vertical_count * 2 >= lines.len());

    if is_mostly_vertical {
        // 竖排：按中心 X 坐标从右向左（降序）
        let mut sorted = lines;
        sorted.sort_by(|a, b| {
            let cx_a = a.left + a.width / 2.0;
            let cx_b = b.left + b.width / 2.0;
            cx_b.partial_cmp(&cx_a).unwrap_or(std::cmp::Ordering::Equal)
        });

        // 将 X 坐标重叠相近的框聚合成同一竖列（增量维护均值）
        struct ColAcc {
            lines: Vec<PaddleLine>,
            sum_cx: f64,
            sum_width: f64,
        }
        let mut columns: Vec<ColAcc> = Vec::new();
        for line in sorted {
            let cx = line.left + line.width / 2.0;
            let target_col = columns.iter_mut().find(|col| {
                let col_cx = col.sum_cx / col.lines.len() as f64;
                let avg_w = col.sum_width / col.lines.len() as f64;
                let tolerance = avg_w.max(line.width) * 0.75;
                (cx - col_cx).abs() <= tolerance
            });
            match target_col {
                Some(col) => {
                    col.sum_cx += cx;
                    col.sum_width += line.width;
                    col.lines.push(line);
                }
                None => columns.push(ColAcc {
                    sum_cx: cx,
                    sum_width: line.width,
                    lines: vec![line],
                }),
            }
        }

        // 每列内部按 Y 坐标从上往下（升序）
        let mut result = Vec::new();
        for col in columns {
            let mut col_lines = col.lines;
            col_lines.sort_by(|a, b| {
                a.top
                    .partial_cmp(&b.top)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            result.extend(col_lines);
        }
        result
    } else {
        // 横排：按中心 Y 坐标从上往下（升序）
        let mut sorted = lines;
        sorted.sort_by(|a, b| {
            let cy_a = a.top + a.height / 2.0;
            let cy_b = b.top + b.height / 2.0;
            cy_a.partial_cmp(&cy_b).unwrap_or(std::cmp::Ordering::Equal)
        });

        // 将 Y 坐标重叠相近的框聚合成同一横行。行内均值（中心 Y / 平均高）用
        // 增量维护：原先每考察一个候选行就整行重算一遍求和，长图（数百框）下
        // 是 O(N²·行长) 的重复劳动。
        struct RowAcc {
            lines: Vec<PaddleLine>,
            sum_cy: f64,
            sum_height: f64,
        }
        let mut rows: Vec<RowAcc> = Vec::new();
        for line in sorted {
            let cy = line.top + line.height / 2.0;
            let target_row = rows.iter_mut().find(|row| {
                let row_cy = row.sum_cy / row.lines.len() as f64;
                let avg_h = row.sum_height / row.lines.len() as f64;
                let tolerance = avg_h.max(line.height) * 0.6;
                (cy - row_cy).abs() <= tolerance
            });
            match target_row {
                Some(row) => {
                    row.sum_cy += cy;
                    row.sum_height += line.height;
                    row.lines.push(line);
                }
                None => rows.push(RowAcc {
                    sum_cy: cy,
                    sum_height: line.height,
                    lines: vec![line],
                }),
            }
        }

        // 每行内部按 X 坐标从左向右（升序）
        let mut result = Vec::new();
        for row in rows {
            let mut row_lines = row.lines;
            row_lines.sort_by(|a, b| {
                a.left
                    .partial_cmp(&b.left)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            result.extend(row_lines);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> PaddleLine {
        PaddleLine {
            text: text.to_string(),
            confidence: 0.9,
            left: 10.0,
            top: 20.0,
            width: 100.0,
            height: 10.0,
        }
    }

    fn vertical_line(text: &str) -> PaddleLine {
        PaddleLine {
            text: text.to_string(),
            confidence: 0.95,
            left: 20.0,
            top: 10.0,
            width: 15.0,
            height: 100.0,
        }
    }

    #[test]
    fn maps_lines_to_ordered_words_with_indices() {
        let words = paddle_lines_to_words(&[line("你好ab"), line("第二行")], 640, 480);
        assert_eq!(words.len(), 6);
        assert_eq!(words[0].text, "你");
        assert_eq!(words[0].line_index, 0);
        assert_eq!(words[0].word_index, 0);
        assert_eq!(words[2].text, "ab");
        assert_eq!(words[2].word_index, 2);
        assert_eq!(words[3].line_index, 1);
        assert!((words[3].confidence - 90.0).abs() < 1e-6);
    }

    #[test]
    fn proportional_boxes_partition_line_and_stay_inside() {
        let words = paddle_lines_to_words(&[line("abcde")], 640, 480);
        assert_eq!(words.len(), 1);
        let w = &words[0];
        assert!((w.left - 10.0).abs() < 1e-6);
        assert!(w.left + w.width <= 10.0 + 100.0 + 1e-6);

        let cjk = paddle_lines_to_words(&[line("你好好")], 640, 480);
        assert_eq!(cjk.len(), 3);
        let total: f64 = cjk.iter().map(|w| w.width).sum();
        assert!((total - 100.0).abs() < 1e-6);
        assert!(cjk[1].left >= cjk[0].left + cjk[0].width - 1e-6);
    }

    #[test]
    fn vertical_lines_partition_proportional_boxes_vertically() {
        let words = paddle_lines_to_words(&[vertical_line("白日依山尽")], 640, 480);
        assert_eq!(words.len(), 5);
        assert_eq!(words[0].text, "白");
        assert_eq!(words[4].text, "尽");
        assert!((words[0].left - 20.0).abs() < 1e-6);
        assert!((words[0].width - 15.0).abs() < 1e-6);
        assert!((words[0].top - 10.0).abs() < 1e-6);
        assert!((words[0].height - 20.0).abs() < 1e-6);
        assert!((words[1].top - 30.0).abs() < 1e-6);
        assert!((words[4].top - 90.0).abs() < 1e-6);

        let total_height: f64 = words.iter().map(|w| w.height).sum();
        assert!((total_height - 100.0).abs() < 1e-6);
    }

    #[test]
    fn sort_paddle_lines_vertical_right_to_left_order() {
        let col1 = PaddleLine {
            text: "第一列（右）".to_string(),
            confidence: 0.9,
            left: 300.0,
            top: 20.0,
            width: 20.0,
            height: 100.0,
        };
        let col2 = PaddleLine {
            text: "第二列（中）".to_string(),
            confidence: 0.9,
            left: 200.0,
            top: 25.0,
            width: 20.0,
            height: 100.0,
        };
        let col3 = PaddleLine {
            text: "第三列（左）".to_string(),
            confidence: 0.9,
            left: 100.0,
            top: 22.0,
            width: 20.0,
            height: 100.0,
        };
        // 输入逆序输入（从左到右）
        let sorted = sort_paddle_lines(vec![col3, col2, col1], false);
        assert_eq!(sorted[0].text, "第一列（右）");
        assert_eq!(sorted[1].text, "第二列（中）");
        assert_eq!(sorted[2].text, "第三列（左）");
    }

    #[test]
    fn empty_lines_yield_no_words() {
        assert!(paddle_lines_to_words(&[], 640, 480).is_empty());
        assert!(paddle_lines_to_words(&[line("   ")], 640, 480).is_empty());
    }

    #[test]
    fn sort_paddle_lines_vertical_clusters_multi_line_columns_with_incremental_mean() {
        // 右列两个框（X 略微抖动：300 与 304，上下排列），左列一个框（X=100）
        let right_bottom = PaddleLine {
            text: "右列下".to_string(),
            confidence: 0.9,
            left: 304.0,
            top: 140.0,
            width: 20.0,
            height: 100.0,
        };
        let right_top = PaddleLine {
            text: "右列上".to_string(),
            confidence: 0.9,
            left: 300.0,
            top: 20.0,
            width: 20.0,
            height: 100.0,
        };
        let left_only = PaddleLine {
            text: "左列".to_string(),
            confidence: 0.9,
            left: 100.0,
            top: 30.0,
            width: 20.0,
            height: 100.0,
        };
        let sorted = sort_paddle_lines(vec![left_only, right_bottom, right_top], true);
        let texts: Vec<&str> = sorted.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["右列上", "右列下", "左列"]);
    }

    #[test]
    fn compute_resize_scale_and_rescale_lines_preserve_original_coordinates() {
        assert!(compute_resize_scale(1920, 1080, 2560).is_none());

        let (new_w, new_h, inv_scale) = compute_resize_scale(5120, 2880, 2560).unwrap();
        assert_eq!(new_w, 2560);
        assert_eq!(new_h, 1440);
        assert!((inv_scale - 2.0).abs() < 1e-6);

        let mut lines = vec![PaddleLine {
            text: "标题".to_string(),
            confidence: 0.95,
            left: 50.0,
            top: 100.0,
            width: 200.0,
            height: 30.0,
        }];
        scale_paddle_lines(&mut lines, inv_scale);
        assert!((lines[0].left - 100.0).abs() < 1e-6);
        assert!((lines[0].top - 200.0).abs() < 1e-6);
        assert!((lines[0].width - 400.0).abs() < 1e-6);
        assert!((lines[0].height - 60.0).abs() < 1e-6);
    }

    #[test]
    fn compute_resize_scale_keeps_aspect_and_returns_inverse_scale() {
        assert_eq!(
            compute_resize_scale(4000, 2000, 2560),
            Some((2560, 1280, 4000.0 / 2560.0))
        );
        assert_eq!(compute_resize_scale(800, 600, 2560), None);
    }
}
