//! 跨设备同步窗口的界面：待审批的配对请求、本机邀请、加入对方、已配对设备。
//! 文案为中英双语，样式沿用设置页的卡片与按钮规格。

use gpui::{
    div, prelude::*, px, App, FocusHandle, FontWeight, IntoElement, MouseButton, SharedString,
    Window,
};
use ipaste_core::model::{AutoSyncMode, DeviceOnline};

use crate::assets::icon;
use crate::sync::LanState;
use crate::theme::{
    mono_font_family, ui_font_family, ThemeMode, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS,
};

/// 用户在同步窗口里能做的操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanAction {
    CreateInvite,
    CancelInvite,
    CopyTicket(String),
    /// 选择了附近设备（显示 PIN 输入框）。
    SelectNearby(String),
    /// 已输入 PIN，进入指纹确认步骤。输入内容在点击时由窗口读取。
    RequestJoinConfirm,
    CancelJoin,
    JoinNearby {
        endpoint_id: String,
    },
    JoinTicket,
    ToggleAutoPush,
    RespondPair {
        request_id: String,
        accept: bool,
    },
    SetSendMode(String, AutoSyncMode),
    SetRecvMode(String, AutoSyncMode),
    Disconnect(String),
    Revoke(String),
    Delete(String),
}

pub struct JoinConfirmation {
    pub endpoint_id: String,
    pub pin: String,
    pub fingerprint: String,
}

/// 窗口的界面状态：来自同步的最新快照，加上用户正在输入的内容。
pub struct LanView {
    pub state: LanState,
    pub zh: bool,
    pub theme: ThemeMode,
    pub selected_nearby: Option<String>,
    /// 输入有误时的提示，只与最近一次操作有关。
    pub input_error: Option<String>,
    /// 第一次点「撤销」记下的设备；再点一次才真正撤销。
    pub confirm_revoke: Option<String>,
    /// 待确认的加入：显示对方指纹，用户确认后才真正发起配对。
    pub confirm_join: Option<JoinConfirmation>,
}

impl LanView {
    pub fn text(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.zh {
            zh
        } else {
            en
        }
    }
}

pub fn render_lan_sync(
    view: &LanView,
    system_dark: bool,
    inputs: JoinInputs,
    on_action: &(impl Fn(LanAction, &mut Window, &mut App) + Clone + 'static),
) -> impl IntoElement {
    let theme = view.theme.resolve(system_dark);
    let zh = view.zh;
    let mut list = div().flex().flex_col().gap(px(12.));

    // 1) 待审批的配对请求：最优先显示。
    if let Some(pending) = &view.state.pending {
        list = list.child(render_pair_approval(pending, zh, theme, on_action));
    }

    // 2) 本机邀请。
    list = list.child(render_invite(view, theme, on_action));

    // 3) 加入对方。
    list = list.child(render_join(view, inputs, theme, on_action));

    // 4) 已配对设备。
    list = list.child(render_devices(view, theme, on_action));

    if let Some(error) = view
        .input_error
        .clone()
        .or_else(|| view.state.join_error.clone())
    {
        list = list.child(
            div()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.danger_border)
                .bg(theme.danger_bg)
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(error),
        );
    }

    div()
        .size_full()
        .font_family(ui_font_family())
        .bg(theme.bg_app)
        .p(px(16.))
        .child(list)
}

/// 把 PIN 显示成 `123 456`。
/// PIN 允许带空格（本机卡片显示成 `123 456`）。
pub fn valid_pin(input: &str) -> bool {
    let pin: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit())
}

pub fn format_pin(pin: &str) -> String {
    if !pin.is_ascii() {
        return pin.to_string();
    }
    match pin.len() {
        6 => format!("{} {}", &pin[..3], &pin[3..]),
        _ => pin.to_string(),
    }
}

// ---- 各区块 ----

fn render_pair_approval(
    pending: &ipaste_sync::lan::PairRequested,
    zh: bool,
    theme: ThemeTokens,
    on_action: &(impl Fn(LanAction, &mut Window, &mut App) + Clone + 'static),
) -> impl IntoElement {
    let t = |zh_text: &'static str, en: &'static str| if zh { zh_text } else { en };
    div()
        .w_full()
        .p(px(12.))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_accent)
        .bg(theme.accent_soft)
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_1)
                .child(format!(
                    "{}  {}",
                    t("配对请求", "Pairing request"),
                    pending.device_name
                )),
        )
        .child(
            div()
                .font_family(mono_font_family())
                .text_size(px(12.))
                .text_color(theme.text_2)
                .child(format!(
                    "{}  {}",
                    t("对方指纹", "Their fingerprint"),
                    pending.fingerprint
                )),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(button(
                    t("拒绝", "Reject"),
                    ButtonStyle::Secondary,
                    theme,
                    {
                        let on_action = on_action.clone();
                        let request_id = pending.request_id.clone();
                        move |window, cx| {
                            on_action(
                                LanAction::RespondPair {
                                    request_id: request_id.clone(),
                                    accept: false,
                                },
                                window,
                                cx,
                            )
                        }
                    },
                ))
                .child(button(t("接受", "Accept"), ButtonStyle::Primary, theme, {
                    let on_action = on_action.clone();
                    let request_id = pending.request_id.clone();
                    move |window, cx| {
                        on_action(
                            LanAction::RespondPair {
                                request_id: request_id.clone(),
                                accept: true,
                            },
                            window,
                            cx,
                        )
                    }
                })),
        )
}

fn render_invite(
    view: &LanView,
    theme: ThemeTokens,
    on_action: &(impl Fn(LanAction, &mut Window, &mut App) + Clone + 'static),
) -> impl IntoElement {
    let zh = view.zh;
    let t = |zh_text: &'static str, en: &'static str| if zh { zh_text } else { en };
    let mut card = card_base(theme).child(card_header(
        icon("wifi", 14.0, theme.accent_strong),
        if view.state.running {
            t("本机邀请", "Your invite")
        } else {
            t("设备同步未启动", "Device sync is not running")
        },
        theme,
    ));
    if !view.state.running {
        return card.child(body_text(
            t(
                "同步服务没有启动成功，请重启 iPaste 后重试。",
                "Sync did not start. Restart iPaste and try again.",
            ),
            theme,
        ));
    }
    card = card.child(auto_push_row(view, theme, on_action));
    match &view.state.invite {
        Some(invite) => {
            card = card
                .child(
                    div()
                    .px(px(14.))
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .font_family(mono_font_family())
                            .text_size(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent_strong)
                            .child(format_pin(&invite.pin)),
                    )
                    .child(mono_line(
                        &format!("{}  {}", t("指纹", "Fingerprint"), invite.fingerprint),
                        theme,
                    ))
                    .child(body_text(
                        t(
                            "在对方设备的「跨设备同步」里选择本机并输入这 6 位数，或把下方邀请码发给对方。",
                            "On the other device, pick this computer and enter the 6 digits, or send them the invite code below.",
                        ),
                        theme,
                    )),
                )
                .child(
                    div()
                        .px(px(14.))
                        .pb(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(CONTROL_RADIUS))
                                .border_1()
                                .border_color(theme.border_hairline)
                                .bg(theme.surface_code)
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_3)
                                .line_height(px(15.))
                                .child(invite.ticket.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(button(
                                    t("复制邀请码", "Copy invite code"),
                                    ButtonStyle::Secondary,
                                    theme,
                                    {
                                        let on_action = on_action.clone();
                                        let ticket = invite.ticket.clone();
                                        move |window, cx| {
                                            on_action(LanAction::CopyTicket(ticket.clone()), window, cx)
                                        }
                                    },
                                ))
                                .child(button(
                                    t("取消邀请", "Cancel invite"),
                                    ButtonStyle::Secondary,
                                    theme,
                                    {
                                        let on_action = on_action.clone();
                                        move |window, cx| on_action(LanAction::CancelInvite, window, cx)
                                    },
                                )),
                        ),
                );
        }
        None => {
            card = card.child(
                div()
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(body_text(
                        t(
                            "生成一个 10 分钟内有效的邀请，用来和另一台设备配对。",
                            "Create an invite valid for 10 minutes to pair with another device.",
                        ),
                        theme,
                    ))
                    .child(button(
                        t("生成邀请", "Create invite"),
                        ButtonStyle::Primary,
                        theme,
                        {
                            let on_action = on_action.clone();
                            move |window, cx| on_action(LanAction::CreateInvite, window, cx)
                        },
                    )),
            );
        }
    }
    card
}

/// 「加入对方」里由窗口提供的两个输入框。
pub struct JoinInputs {
    pub pin: gpui::AnyElement,
    pub ticket: gpui::AnyElement,
}

fn render_join(
    view: &LanView,
    inputs: JoinInputs,
    theme: ThemeTokens,
    on_action: &(impl Fn(LanAction, &mut Window, &mut App) + Clone + 'static),
) -> impl IntoElement {
    let zh = view.zh;
    let t = |zh_text: &'static str, en: &'static str| if zh { zh_text } else { en };
    let mut card = card_base(theme).child(card_header(
        icon("wifi", 14.0, theme.accent_strong),
        t("加入对方", "Join a device"),
        theme,
    ));
    if view.state.joining {
        return card.child(body_text(
            t(
                "正在连接，等待对方确认配对…",
                "Connecting and waiting for approval…",
            ),
            theme,
        ));
    }
    if view.state.nearby.is_empty() {
        card = card.child(body_text(
            t(
                "同一局域网内没有发现正在邀请的设备。请让对方先生成邀请。",
                "No inviting device found on this network. Ask the other person to create an invite first.",
            ),
            theme,
        ));
    } else {
        card = card.child(
            div()
                .px(px(6.))
                .py(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(view.state.nearby.iter().map(|peer| {
                    let selected =
                        view.selected_nearby.as_deref() == Some(peer.endpoint_id.as_str());
                    let endpoint_id = peer.endpoint_id.clone();
                    let on_action = on_action.clone();
                    activatable(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(CONTROL_RADIUS))
                            .cursor_pointer()
                            .bg(if selected {
                                theme.row_selected
                            } else {
                                theme.surface
                            })
                            .hover(move |s| s.bg(theme.surface_hover))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.5))
                            .text_color(theme.text_1)
                            .child(peer.device_name.clone()),
                        move |window, cx| {
                            on_action(LanAction::SelectNearby(endpoint_id.clone()), window, cx)
                        },
                    )
                })),
        );
    }
    // 选中附近设备后输入对方屏幕上显示的 6 位 PIN。
    if view.selected_nearby.is_some() {
        let selected_name = view
            .state
            .nearby
            .iter()
            .find(|p| Some(p.endpoint_id.as_str()) == view.selected_nearby.as_deref())
            .map(|p| p.device_name.clone())
            .unwrap_or_default();
        card = card.child(
            div()
                .px(px(14.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(body_text(
                    format!("{}  {}", t("输入", "Enter the PIN shown on"), selected_name),
                    theme,
                ))
                .child(div().w(px(160.)).child(inputs.pin))
                .child(button(
                    t("继续", "Continue"),
                    ButtonStyle::Primary,
                    theme,
                    {
                        let on_action = on_action.clone();
                        move |window, cx| on_action(LanAction::RequestJoinConfirm, window, cx)
                    },
                )),
        );
    }
    if let Some(JoinConfirmation {
        endpoint_id,
        fingerprint,
        ..
    }) = &view.confirm_join
    {
        card = card.child(
            div()
                .px(px(14.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(body_text(
                    format!(
                        "{}  {}",
                        t(
                            "请核对对方屏幕上显示的指纹",
                            "Check that this matches the fingerprint shown on their screen"
                        ),
                        fingerprint
                    ),
                    theme,
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button(t("返回", "Back"), ButtonStyle::Secondary, theme, {
                            let on_action = on_action.clone();
                            move |window, cx| on_action(LanAction::CancelJoin, window, cx)
                        }))
                        .child(button(
                            t("确认配对", "Confirm and pair"),
                            ButtonStyle::Primary,
                            theme,
                            {
                                let on_action = on_action.clone();
                                let endpoint_id = endpoint_id.clone();
                                move |window, cx| {
                                    on_action(
                                        LanAction::JoinNearby {
                                            endpoint_id: endpoint_id.clone(),
                                        },
                                        window,
                                        cx,
                                    )
                                }
                            },
                        )),
                ),
        );
    }
    // 不在同一局域网时，用对方发来的邀请码加入。
    card = card.child(
        div()
            .px(px(14.))
            .py(px(10.))
            .border_t_1()
            .border_color(theme.border_hairline)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(body_text(
                t(
                    "不在同一网络？把对方发来的邀请码粘贴到这里。",
                    "Not on the same network? Paste the invite code you received.",
                ),
                theme,
            ))
            .child(inputs.ticket)
            .child(button(
                t("用邀请码加入", "Join with invite code"),
                ButtonStyle::Primary,
                theme,
                {
                    let on_action = on_action.clone();
                    move |window, cx| on_action(LanAction::JoinTicket, window, cx)
                },
            )),
    );

    card
}

fn render_devices(
    view: &LanView,
    theme: ThemeTokens,
    on_action: &(impl Fn(LanAction, &mut Window, &mut App) + Clone + 'static),
) -> impl IntoElement {
    let zh = view.zh;
    let t = |zh_text: &'static str, en: &'static str| if zh { zh_text } else { en };
    let mut card = card_base(theme).child(card_header(
        icon("shield", 14.0, theme.accent_strong),
        &format!(
            "{}  {}",
            t("已配对设备", "Paired devices"),
            view.state.devices.len()
        ),
        theme,
    ));
    if view.state.devices.is_empty() {
        return card.child(body_text(
            t(
                "还没有配对的设备。生成邀请，或加入对方的邀请。",
                "No paired devices yet. Create an invite, or join one.",
            ),
            theme,
        ));
    }
    for (index, info) in view.state.devices.iter().enumerate() {
        let device = &info.device;
        let revoked = device.revoked_at.is_some();
        let online = matches!(info.online, DeviceOnline::Connected);
        let mut row = div()
            .w_full()
            .px(px(14.))
            .py(px(10.))
            .when(index + 1 < view.state.devices.len(), |row| {
                row.border_t_1().border_color(theme.border_hairline)
            })
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if revoked { theme.text_3 } else { theme.text_1 })
                            .child(device.device_name.clone()),
                    )
                    .child(status_dot(
                        if revoked {
                            t("已撤销", "Revoked")
                        } else if online {
                            t("在线", "Online")
                        } else {
                            t("离线", "Offline")
                        },
                        online && !revoked,
                        theme,
                    )),
            );
        if !revoked {
            row = row.child(mode_row(
                zh,
                t("发送", "Send"),
                &device.node_id,
                device.auto_sync_mode,
                LanAction::SetSendMode,
                on_action,
                theme,
            ));
            row = row.child(mode_row(
                zh,
                t("接收", "Receive"),
                &device.node_id,
                device.recv_auto_sync_mode,
                LanAction::SetRecvMode,
                on_action,
                theme,
            ));
        }
        let mut actions = div().flex().flex_wrap().gap(px(6.));
        if revoked {
            actions = actions.child(small_button(t("删除", "Delete"), theme, {
                let on_action = on_action.clone();
                let node_id = device.node_id.clone();
                move |window, cx| on_action(LanAction::Delete(node_id.clone()), window, cx)
            }));
        } else {
            if online {
                actions = actions.child(small_button(t("断开", "Disconnect"), theme, {
                    let on_action = on_action.clone();
                    let node_id = device.node_id.clone();
                    move |window, cx| on_action(LanAction::Disconnect(node_id.clone()), window, cx)
                }));
            }
            let armed = view.confirm_revoke.as_deref() == Some(device.node_id.as_str());
            actions = actions.child(small_button(
                if armed {
                    t("确认撤销", "Confirm revoke")
                } else {
                    t("撤销", "Revoke")
                },
                theme,
                {
                    let on_action = on_action.clone();
                    let node_id = device.node_id.clone();
                    move |window, cx| on_action(LanAction::Revoke(node_id.clone()), window, cx)
                },
            ));
        }
        row = row.child(actions);
        card = card.child(row);
    }
    card
}

/// 一行「发送 / 接收」模式三态选择。
#[allow(clippy::too_many_arguments)]
fn mode_row(
    zh: bool,
    label: &str,
    node_id: &str,
    current: AutoSyncMode,
    make: fn(String, AutoSyncMode) -> LanAction,
    on_action: &(impl Fn(LanAction, &mut Window, &mut App) + Clone + 'static),
    theme: ThemeTokens,
) -> impl IntoElement {
    let zh_label = label;
    let mut row = div().flex().items_center().gap(px(8.)).child(
        div()
            .w(px(44.))
            .text_size(px(11.5))
            .text_color(theme.text_3)
            .child(zh_label.to_string()),
    );
    for (mode, zh_text, en_text) in [
        (AutoSyncMode::TextOnly, "仅文本", "Text"),
        (AutoSyncMode::All, "全部", "All"),
        (AutoSyncMode::Off, "关闭", "Off"),
    ] {
        let selected = current == mode;
        let on_action = on_action.clone();
        let node_id = node_id.to_string();
        row = row.child(activatable(
            div()
                .px(px(9.))
                .py(px(3.))
                .rounded(px(CONTROL_RADIUS))
                .cursor_pointer()
                .border_1()
                .border_color(if selected {
                    theme.border_accent
                } else {
                    theme.border_hairline
                })
                .bg(if selected {
                    theme.accent_soft
                } else {
                    theme.surface
                })
                .text_size(px(11.))
                .text_color(if selected {
                    theme.accent_strong
                } else {
                    theme.text_2
                })
                .child(if zh { zh_text } else { en_text }),
            move |window, cx| on_action(make(node_id.clone(), mode), window, cx),
        ));
    }
    row
}

fn status_dot(label: &str, positive: bool, theme: ThemeTokens) -> impl IntoElement {
    div()
        .px(px(7.))
        .py(px(1.))
        .rounded_full()
        .border_1()
        .border_color(if positive {
            theme.success_border
        } else {
            theme.border_hairline
        })
        .bg(if positive {
            theme.success_soft
        } else {
            theme.surface_inset
        })
        .text_size(px(10.5))
        .text_color(if positive {
            theme.success
        } else {
            theme.text_3
        })
        .child(label.to_string())
}

fn small_button(
    label: &str,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    activatable(
        div()
            .h(px(24.))
            .px(px(9.))
            .rounded(px(CONTROL_RADIUS))
            .cursor_pointer()
            .border_1()
            .border_color(theme.border_hairline)
            .text_size(px(11.5))
            .text_color(theme.text_2)
            .flex()
            .items_center()
            .child(label.to_string()),
        on_click,
    )
}

/// 「自动同步」总开关：发送与接收共用，新装默认关闭。
fn auto_push_row(
    view: &LanView,
    theme: ThemeTokens,
    on_action: &(impl Fn(LanAction, &mut Window, &mut App) + Clone + 'static),
) -> impl IntoElement {
    let t = |zh: &'static str, en: &'static str| if view.zh { zh } else { en };
    let on = view.state.auto_push_on;
    div()
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_1)
                        .child(t("自动同步", "Auto sync")),
                )
                .child(body_text(
                    t(
                        "开启后，复制的内容会自动发给在线的已配对设备；对方发来的内容自动进入历史并写入剪贴板。",
                        "When on, copied clips go to online paired devices automatically, and clips they send are added to your history and clipboard.",
                    ),
                    theme,
                ))
                .child(status_dot(
                    if on { t("已开启", "On") } else { t("已关闭", "Off") },
                    on,
                    theme,
                )),
        )
        .child(button(
            if on {
                t("关闭", "Turn off")
            } else {
                t("开启", "Turn on")
            },
            ButtonStyle::Secondary,
            theme,
            {
                let on_action = on_action.clone();
                move |window, cx| on_action(LanAction::ToggleAutoPush, window, cx)
            },
        ))
}

// 一次渲染期间可点击元素按创建顺序取用的焦点句柄。视图函数拿不到 `Context`，
// 所以由窗口在渲染前设置、渲染后清除（见 `LanSyncWindow::render`）。
thread_local! {
    static FOCUS_POOL: std::cell::RefCell<(Vec<FocusHandle>, usize)> =
        const { std::cell::RefCell::new((Vec::new(), 0)) };
}

pub(crate) fn set_focus_pool(handles: Vec<FocusHandle>) {
    FOCUS_POOL.with(|slot| *slot.borrow_mut() = (handles, 0));
}

pub(crate) fn clear_focus_pool() {
    FOCUS_POOL.with(|slot| *slot.borrow_mut() = (Vec::new(), 0));
}

/// 这次渲染到目前为止用掉的句柄数：窗口据此为下一帧准备足够多的句柄。
pub(crate) fn focus_handles_used() -> usize {
    FOCUS_POOL.with(|slot| slot.borrow().1)
}

fn next_focus() -> Option<FocusHandle> {
    FOCUS_POOL.with(|slot| {
        let mut slot = slot.borrow_mut();
        let used = slot.1;
        let handle = slot.0.get(used).cloned();
        if handle.is_some() {
            slot.1 += 1;
        }
        handle
    })
}

/// 让可点击元素也能用键盘操作：Tab 可到达，回车或空格触发。
/// 当前渲染的句柄用完时元素仍可点击，只是跳过键盘操作。
fn activatable(
    el: gpui::Div,
    on_activate: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> gpui::Div {
    let Some(focus) = next_focus() else { return el };
    let on_key = on_activate.clone();
    el.track_focus(&focus)
        .tab_index(0)
        .on_key_down(move |event, window, cx| {
            let key = event.keystroke.key.as_str();
            if key.eq_ignore_ascii_case("enter") || key == "space" {
                cx.stop_propagation();
                on_key(window, cx);
            }
        })
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            cx.stop_propagation();
            on_activate(window, cx);
        })
}

// ---- 通用小部件（样式与设置页一致）----

#[derive(Clone, Copy)]
enum ButtonStyle {
    Primary,
    Secondary,
}

fn button(
    label: &str,
    style: ButtonStyle,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let (bg, fg) = match style {
        ButtonStyle::Primary => (theme.accent_fill, theme.on_accent_fill),
        ButtonStyle::Secondary => (theme.surface_inset, theme.text_1),
    };
    activatable(
        div()
            .h(px(28.))
            .px(px(12.))
            .rounded(px(CONTROL_RADIUS))
            .cursor_pointer()
            .bg(bg)
            .text_color(fg)
            .flex()
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .child(label.to_string()),
        on_click,
    )
}

fn card_base(theme: ThemeTokens) -> gpui::Div {
    div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .overflow_hidden()
}

fn card_header(icon_el: impl IntoElement, title: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w_full()
        .px(px(14.))
        .py(px(9.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .flex()
        .items_center()
        .gap(px(7.))
        .child(icon_el)
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_1)
                .child(title.to_string()),
        )
}

fn body_text(text: impl Into<SharedString>, theme: ThemeTokens) -> impl IntoElement {
    div()
        .px(px(14.))
        .py(px(10.))
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(theme.text_2)
        .child(text.into())
}

fn mono_line(text: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .font_family(mono_font_family())
        .text_size(px(11.5))
        .text_color(theme.text_2)
        .child(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_display_and_validation_agree() {
        assert_eq!(format_pin("123456"), "123 456");
        assert!(
            format_pin("ééé").len() == 6,
            "非 ASCII 输入原样返回，不 panic"
        );
        assert!(valid_pin("123 456"));
        assert!(valid_pin("123456"));
        assert!(!valid_pin("12345"));
        assert!(!valid_pin("12345a"));
        assert!(!valid_pin(""));
    }
}
