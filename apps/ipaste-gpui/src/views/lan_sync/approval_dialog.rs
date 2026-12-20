//! 高优先级配对审批横幅：在高频状态事件洪峰下依然确保审批请求可见。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};
use ipaste_sync::lan::service::PendingApproval;

use crate::assets::icon;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS};

pub fn render_approval_dialog(
    approvals: &[PendingApproval],
    theme: ThemeTokens,
) -> impl IntoElement {
    if approvals.is_empty() {
        return div();
    }
    div()
        .w_full()
        .p(px(12.))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.accent)
        .bg(theme.row_selected)
        .flex()
        .flex_col()
        .gap(px(8.))
        .children(approvals.iter().map(|req| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("shield", 15.0, theme.accent_strong))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent_strong)
                                        .child(format!("待确认配对请求：{}", req.device_name)),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .text_size(px(10.5))
                                        .text_color(theme.text_2)
                                        .child(req.peer_id.clone()),
                                ),
                        ),
                )
                .child(
                    div()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .bg(theme.accent_fill)
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.on_accent_fill)
                        .child("Approve / Reject"),
                )
        }))
}
