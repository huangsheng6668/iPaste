//! 高优先级配对审批横幅：在高频状态事件洪峰下依然确保审批请求可见。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_sync::lan::service::PendingApproval;

use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_approval_dialog(
    approvals: &[PendingApproval],
    theme: ThemeTokens,
) -> impl IntoElement {
    if approvals.is_empty() {
        return div();
    }
    div()
        .w_full()
        .p(px(10.))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.accent)
        .bg(theme.row_selected)
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(approvals.iter().map(|req| {
            div()
                .text_size(px(12.))
                .text_color(theme.accent_strong)
                .child(format!(
                    "Pairing request from {} ({}) — Approve / Reject",
                    req.device_name, req.peer_id
                ))
        }))
}
