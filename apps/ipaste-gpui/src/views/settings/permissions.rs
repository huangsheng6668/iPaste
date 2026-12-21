//! 设置：系统权限分组（支持实时检测、主动请求授权、跳转系统隐私设置；拒绝时仍保持基本剪贴板历史可用）。

use gpui::{div, prelude::*, px, App, IntoElement, Window};
use ipaste_core::model::Language;
use ipaste_platform::permissions::PermissionKind;

use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeTokens, CONTROL_RADIUS};
use crate::views::settings::general::{
    action_btn, feedback_banner, section_header, settings_card, stacked_setting_row, status_pill,
    BtnStyle,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionsAction {
    Request(PermissionKind),
    OpenSettings(PermissionKind),
    Refresh,
}

#[allow(clippy::too_many_arguments)]
pub fn render_permissions_section(
    accessibility_granted: bool,
    screen_recording_granted: bool,
    language: Language,
    feedback: Option<&(bool, String)>,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(PermissionsAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let zh = matches!(language, Language::System | Language::ZhCn);
    let granted = if zh { "已授权" } else { "Granted" };
    let pending = if zh { "未授权" } else { "Not Granted" };

    let on_req_ax = on_action.clone();
    let on_open_ax = on_action.clone();
    let on_req_sr = on_action.clone();
    let on_open_sr = on_action.clone();
    let on_refresh = on_action;

    #[cfg(target_os = "macos")]
    let platform_note = if zh {
        "在“系统设置 → 隐私与安全性”中勾选 iPaste 后状态会自动刷新；屏幕录制权限更改后可能需要重新启动应用生效。"
    } else {
        "Enable iPaste in System Settings → Privacy & Security; status refreshes automatically. Screen Recording may require relaunch."
    };
    #[cfg(not(target_os = "macos"))]
    let platform_note = if zh {
        "Windows 桌面会话默认允许剪贴板监听、直接回贴与截图 OCR，无需额外 TCC 授权；若目标程序以管理员权限运行，请同样以管理员权限启动 iPaste。"
    } else {
        "Windows desktop sessions allow clipboard monitoring, paste, and capture by default. Elevate iPaste if pasting into elevated apps."
    };

    let ax_controls = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(status_pill(
            if accessibility_granted {
                granted
            } else {
                pending
            },
            accessibility_granted,
            theme,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(!accessibility_granted, |el| {
                    let cb = on_req_ax.clone();
                    el.child(action_btn(
                        if zh {
                            "请求授权"
                        } else {
                            "Grant Permission"
                        },
                        Some("shield"),
                        BtnStyle::Primary,
                        theme,
                        move |w, cx| {
                            cb(
                                PermissionsAction::Request(PermissionKind::Accessibility),
                                w,
                                cx,
                            )
                        },
                    ))
                })
                .child(action_btn(
                    if zh {
                        "打开系统设置"
                    } else {
                        "System Settings"
                    },
                    None,
                    BtnStyle::Secondary,
                    theme,
                    move |w, cx| {
                        on_open_ax(
                            PermissionsAction::OpenSettings(PermissionKind::Accessibility),
                            w,
                            cx,
                        )
                    },
                )),
        );

    let sr_controls = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(status_pill(
            if screen_recording_granted {
                granted
            } else {
                pending
            },
            screen_recording_granted,
            theme,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(!screen_recording_granted, |el| {
                    let cb = on_req_sr.clone();
                    el.child(action_btn(
                        if zh {
                            "请求授权"
                        } else {
                            "Grant Permission"
                        },
                        Some("shield"),
                        BtnStyle::Primary,
                        theme,
                        move |w, cx| {
                            cb(
                                PermissionsAction::Request(PermissionKind::ScreenRecording),
                                w,
                                cx,
                            )
                        },
                    ))
                })
                .child(action_btn(
                    if zh {
                        "打开系统设置"
                    } else {
                        "System Settings"
                    },
                    None,
                    BtnStyle::Secondary,
                    theme,
                    move |w, cx| {
                        on_open_sr(
                            PermissionsAction::OpenSettings(PermissionKind::ScreenRecording),
                            w,
                            cx,
                        )
                    },
                )),
        );

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(10.))
                .child(div().flex_1().min_w_0().child(section_header(
                    strings.settings_permissions,
                    if zh {
                        "辅助功能用于直接回贴目标应用，屏幕录制用于区域截图 OCR；未授权不影响历史管理"
                    } else {
                        "Accessibility enables direct paste; Screen Recording enables region OCR"
                    },
                    theme,
                )))
                .child(action_btn(
                    if zh { "重新检测" } else { "Refresh" },
                    Some("refresh-cw"),
                    BtnStyle::Secondary,
                    theme,
                    move |w, cx| on_refresh(PermissionsAction::Refresh, w, cx),
                )),
        )
        .child(
            settings_card(theme)
                .child(stacked_setting_row(
                    if zh {
                        "辅助功能（直接回贴）"
                    } else {
                        "Accessibility (Direct Paste)"
                    },
                    if zh {
                        "允许 iPaste 向之前聚焦的应用发送粘贴按键"
                    } else {
                        "Allow iPaste to paste selected clips into the previously focused app"
                    },
                    ax_controls,
                    true,
                    theme,
                ))
                .child(stacked_setting_row(
                    if zh {
                        "屏幕录制（截图 OCR）"
                    } else {
                        "Screen Recording (Screenshot OCR)"
                    },
                    if zh {
                        "允许截取多显示器画面进行本地或云端文字识别"
                    } else {
                        "Capture display frames for local or cloud OCR extraction"
                    },
                    sr_controls,
                    false,
                    theme,
                )),
        )
        .child(feedback_banner(feedback, theme))
        .child(
            div()
                .w_full()
                .px(px(12.))
                .py(px(9.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_inset)
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(theme.text_3)
                .child(platform_note),
        )
}
