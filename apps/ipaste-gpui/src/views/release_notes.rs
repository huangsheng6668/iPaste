//! 更新说明的轻量 Markdown 解析与渲染。
//!
//! 更新清单里的发布说明是 Markdown 文本；弹窗直接把它当纯文本显示会露出 `##`、`**`、
//! 反引号等标记。这里只识别发布说明实际用到的块级结构（标题、段落、列表、围栏代码），
//! 行内只做去标记处理——日志是纯展示文本，不执行也不渲染任何 HTML。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};

use crate::theme::{mono_font_family, ThemeTokens};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseNotesBlock {
    Heading(String),
    Paragraph(String),
    Bullet(String),
    Code(String),
}

/// 把发布说明 Markdown 切成块：标题、段落（连续行合并）、列表项、围栏代码。
/// 未闭合的围栏按代码块收尾，保证已收集的内容不丢。
pub fn parse_release_notes(markdown: &str) -> Vec<ReleaseNotesBlock> {
    let normalized = markdown.replace("\r\n", "\n");
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut code: Option<Vec<&str>> = None;

    fn flush_paragraph(paragraph: &mut Vec<&str>, blocks: &mut Vec<ReleaseNotesBlock>) {
        if !paragraph.is_empty() {
            let text = clean_inline(&paragraph.join(" "));
            if !text.is_empty() {
                blocks.push(ReleaseNotesBlock::Paragraph(text));
            }
            paragraph.clear();
        }
    }

    for raw_line in normalized.split('\n') {
        let line = raw_line.trim();

        if let Some(buffer) = code.as_mut() {
            if line.starts_with("```") {
                blocks.push(ReleaseNotesBlock::Code(
                    code.take()
                        .map_or_else(String::new, |done| done.join("\n").trim_end().to_string()),
                ));
            } else {
                buffer.push(raw_line.trim_end());
            }
            continue;
        }
        if line.starts_with("```") {
            flush_paragraph(&mut paragraph, &mut blocks);
            code = Some(Vec::new());
            continue;
        }
        if line.is_empty() || is_horizontal_rule(line) {
            flush_paragraph(&mut paragraph, &mut blocks);
            continue;
        }
        if let Some(heading) = strip_heading(line) {
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(ReleaseNotesBlock::Heading(clean_inline(heading)));
            continue;
        }
        if let Some(item) = strip_list_marker(line) {
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(ReleaseNotesBlock::Bullet(clean_inline(item)));
            continue;
        }
        paragraph.push(line);
    }
    flush_paragraph(&mut paragraph, &mut blocks);
    if let Some(buffer) = code.take() {
        blocks.push(ReleaseNotesBlock::Code(
            buffer.join("\n").trim_end().to_string(),
        ));
    }
    blocks
}

/// 去掉行内标记：丢弃 `*`/`**`、`__` 与反引号；`[文本](链接)` 展开为「文本 (链接)」。
/// 单个下划线保留，避免改坏标识符；切分点都是 ASCII，不会落在多字节字符中间。
fn clean_inline(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find(['[', '*', '_', '`']) {
        let (head, tail) = rest.split_at(pos);
        out.push_str(head);
        match tail.as_bytes()[0] {
            b'[' => {
                let link = tail.find("](").and_then(|close| {
                    let url_start = close + 2;
                    tail[url_start..]
                        .find(')')
                        .map(|url_end| (close, url_start + url_end + 1))
                });
                if let Some((close, end)) = link {
                    out.push_str(&tail[1..close]);
                    out.push_str(" (");
                    out.push_str(&tail[close + 2..end - 1]);
                    out.push(')');
                    rest = &tail[end..];
                } else {
                    out.push('[');
                    rest = &tail[1..];
                }
            }
            b'*' => {
                let run = tail.bytes().take_while(|b| *b == b'*').count();
                rest = &tail[run..];
            }
            b'_' if tail.starts_with("__") => rest = &tail[2..],
            b'_' => {
                out.push('_');
                rest = &tail[1..];
            }
            _ => rest = &tail[1..],
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn is_horizontal_rule(line: &str) -> bool {
    let mut chars = line.chars();
    chars
        .next()
        .is_some_and(|first| matches!(first, '-' | '*' | '_') && chars.all(|c| c == first))
        && line.chars().count() >= 3
}

/// `## 标题` → `标题`；`#` 后必须跟空白，`#hashtag` 不算标题。
fn strip_heading(line: &str) -> Option<&str> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let follows_space = line
        .as_bytes()
        .get(level)
        .is_some_and(u8::is_ascii_whitespace);
    (1..=6)
        .contains(&level)
        .then_some(follows_space)
        .and_then(|ok| ok.then(|| line[level..].trim()))
}

/// `- 条目`、`* 条目`、`+ 条目`、`1. 条目`、`1) 条目` → 条目正文。
fn strip_list_marker(line: &str) -> Option<&str> {
    if let Some(rest) = ["- ", "* ", "+ "]
        .into_iter()
        .find_map(|marker| line.strip_prefix(marker))
    {
        return Some(rest.trim());
    }
    let bytes = line.as_bytes();
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let ordered = digits > 0
        && matches!(bytes.get(digits), Some(b'.') | Some(b')'))
        && bytes.get(digits + 1) == Some(&b' ');
    ordered.then(|| line[digits + 2..].trim())
}

pub fn render_release_notes(blocks: &[ReleaseNotesBlock], theme: ThemeTokens) -> impl IntoElement {
    let body_text = |text: String| {
        div()
            .text_size(px(12.5))
            .line_height(px(19.))
            .text_color(theme.text_2)
            .child(text)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .children(blocks.iter().map(|block| {
            match block {
                ReleaseNotesBlock::Heading(text) => div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_1)
                    .child(text.clone())
                    .into_any_element(),
                ReleaseNotesBlock::Paragraph(text) => body_text(text.clone()).into_any_element(),
                ReleaseNotesBlock::Bullet(text) => div()
                    .flex()
                    .flex_row()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(19.))
                            .text_color(theme.text_3)
                            .child("•"),
                    )
                    .child(div().flex_1().min_w_0().child(body_text(text.clone())))
                    .into_any_element(),
                ReleaseNotesBlock::Code(text) => div()
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(4.))
                    .bg(theme.surface_inset)
                    .font_family(mono_font_family())
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(theme.text_1)
                    .child(text.clone())
                    .into_any_element(),
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::ReleaseNotesBlock::*;
    use super::*;

    #[test]
    fn parses_headings_paragraphs_bullets_and_fenced_code() {
        let notes = "## 标题 A\r\n\r\n第一段第一行\n第一段第二行\n\n- 条目一\n* 条目二\n1. 条目三\n\n```bash\nbash install.sh\n--flag\n```\n\n尾段\n";
        assert_eq!(
            parse_release_notes(notes),
            vec![
                Heading("标题 A".into()),
                Paragraph("第一段第一行 第一段第二行".into()),
                Bullet("条目一".into()),
                Bullet("条目二".into()),
                Bullet("条目三".into()),
                Code("bash install.sh\n--flag".into()),
                Paragraph("尾段".into()),
            ]
        );
    }

    #[test]
    fn strips_inline_markers_and_unwraps_links() {
        let notes = "**加粗** 与 `code`，见 [发布页](https://example.com/x) 和 [未闭合链接，以及 a_b_c 与snake_case";
        assert_eq!(
            parse_release_notes(notes),
            vec![Paragraph(
                "加粗 与 code，见 发布页 (https://example.com/x) 和 [未闭合链接，以及 a_b_c 与snake_case".into()
            )]
        );
    }

    #[test]
    fn blank_notes_produce_no_blocks() {
        assert!(parse_release_notes("").is_empty());
        assert!(parse_release_notes("  \n\r\n\t\n").is_empty());
    }

    #[test]
    fn unclosed_code_fence_still_keeps_collected_lines() {
        assert_eq!(
            parse_release_notes("说明\n```\nabc\n def "),
            vec![Paragraph("说明".into()), Code("abc\n def".into())]
        );
    }

    #[test]
    fn horizontal_rules_are_dropped() {
        assert_eq!(
            parse_release_notes("前\n\n---\n\n后"),
            vec![Paragraph("前".into()), Paragraph("后".into())]
        );
    }
}
