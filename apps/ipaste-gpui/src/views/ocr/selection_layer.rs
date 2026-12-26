//! 截图全屏遮罩的选区绘制层：冻结帧 + 选区外压暗 + 选区描边与尺寸标签（无状态纯渲染）。

use std::sync::Arc;

use gpui::{div, img, prelude::*, px, ObjectFit, RenderImage, StyledImage};

use crate::overlay_state::OverlayRect;
use crate::theme::ThemeTokens;

/// 选区外压暗遮罩（约 35% 不透明黑）。
fn selection_dim() -> gpui::Rgba {
    gpui::rgba(0x0000005A)
}

/// 一块绝对定位的半透明矩形。
fn dim_rect(left: f32, top: f32, width: f32, height: f32) -> gpui::Div {
    div()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(width))
        .h(px(height))
        .bg(selection_dim())
}

/// 选区之外四个方向（上、下、左、右）各自的压暗矩形几何：`(left, top, width, height)`。
fn dim_rects(rect: OverlayRect, viewport: (f32, f32)) -> [(f32, f32, f32, f32); 4] {
    let (vw, vh) = viewport;
    let right = rect.left + rect.width;
    let bottom = rect.top + rect.height;
    [
        (0.0, 0.0, vw, rect.top),
        (0.0, bottom, vw, (vh - bottom).max(0.0)),
        (0.0, rect.top, rect.left, rect.height),
        (right, rect.top, (vw - right).max(0.0), rect.height),
    ]
}

/// 选区外的压暗层：四块矩形合起来恰好覆盖视口减去选区。
fn dim_outside(rect: OverlayRect, viewport: (f32, f32)) -> impl IntoElement {
    div().size_full().children(
        dim_rects(rect, viewport)
            .into_iter()
            .map(|(left, top, width, height)| dim_rect(left, top, width, height)),
    )
}

/// 选区描边（1px 强调色）与右下角的 `{width} x {height}` 标签。
fn selection_outline(rect: OverlayRect, theme: ThemeTokens) -> impl IntoElement {
    let label = format!(
        "{} x {}",
        rect.width.round() as i64,
        rect.height.round() as i64
    );
    div()
        .absolute()
        .left(px(rect.left))
        .top(px(rect.top))
        .w(px(rect.width))
        .h(px(rect.height))
        .border_1()
        .border_color(theme.accent)
        .child(
            div()
                .absolute()
                .bottom(px(4.))
                .right(px(4.))
                .px(px(4.))
                .py(px(2.))
                .bg(theme.surface)
                .text_xs()
                .text_color(theme.text_1)
                .child(label),
        )
}

/// 绘制选区层：`frame` 为冻结帧，`selection` 为当前拖拽中的规范化选区。
///
/// 冻结帧拉伸铺满窗口；未拖拽时整体压暗，拖拽后仅压暗选区之外的区域。
pub fn render_selection_layer(
    frame: Option<Arc<RenderImage>>,
    selection: Option<OverlayRect>,
    viewport: (f32, f32),
    theme: ThemeTokens,
) -> impl IntoElement {
    let mut root = div().size_full().relative();
    if let Some(frame) = frame {
        root = root.child(img(frame).size_full().object_fit(ObjectFit::Fill));
    } else {
        root = root.bg(theme.bg_app);
    }
    let dimmer = match selection {
        Some(rect) => div().size_full().child(dim_outside(rect, viewport)),
        None => div().size_full().bg(selection_dim()),
    };
    root.child(dimmer)
        .children(selection.map(|rect| selection_outline(rect, theme)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: (f32, f32) = (800.0, 600.0);

    #[test]
    fn dim_rects_cover_viewport_minus_selection() {
        let rect = OverlayRect {
            left: 100.0,
            top: 50.0,
            width: 200.0,
            height: 100.0,
        };
        let rects = dim_rects(rect, VIEWPORT);
        let covered: f32 = rects.iter().map(|(_, _, w, h)| w * h).sum();
        let viewport_area = VIEWPORT.0 * VIEWPORT.1;
        let selection_area = rect.width * rect.height;
        assert!((covered - (viewport_area - selection_area)).abs() < 0.01);
        assert!(rects.iter().all(|(_, _, w, h)| *w >= 0.0 && *h >= 0.0));
    }

    #[test]
    fn dim_rects_have_no_negative_sizes_when_selection_touches_edges() {
        let rect = OverlayRect {
            left: 100.0,
            top: 50.0,
            width: 700.0,
            height: 550.0,
        };
        let rects = dim_rects(rect, VIEWPORT);
        assert!(rects.iter().all(|(_, _, w, h)| *w >= 0.0 && *h >= 0.0));
        // 选区贴右下角：右侧与下侧压暗块退化为 0 尺寸
        assert_eq!(rects[1].2, 800.0);
        assert_eq!(rects[1].3, 0.0);
        assert_eq!(rects[3].2, 0.0);
    }
}
