//! 截图流程编排：热键 → 检查模型 → 隐藏主面板 → 冻结全部显示器 → 每块屏一扇遮罩窗 →
//! 拖拽选区 → 裁剪 → 写入历史 → 交接结果窗。
//!
//! 设计约束：
//! - [`reduce_screenshot_flow`] 是纯状态机：只产出效果序列，不执行 I/O、不拼接文案；
//! - 流程视图只在 GPUI 主线程运行，所有阻塞工作经 `UiTask` 在后台完成，
//!   取消会话一律走异步形式，绝不在主线程同步抢截图会话锁；
//! - 离开 `Selecting` / `Finishing` 的每条路径都会释放会话并关闭全部遮罩窗；
//! - 主面板只在本流程确实隐藏了它的情况下才恢复。

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AsyncApp, Context, Entity, Subscription, Task, WeakEntity, WindowHandle};
use ipaste_core::error::AppError;
use ipaste_core::model::{AppSettings, ClipItem, Language, OcrEngine, OcrMode};
use ipaste_platform::capture::{DisplayFrame, LogicalSelection};

#[cfg(not(target_os = "windows"))]
use crate::app::open_ocr_result_window;
use crate::app::{open_overlay_window, open_settings_window_at};
use crate::image_util::frame_to_render_image;
use crate::ocr_runtime::{capture_error_reason_of, ScreenshotBegin, ScreenshotCrop};
use crate::overlay_state::OverlayOutcome;
use crate::services::AppCommands;
use crate::windows::ocr_overlay::{OcrOverlayWindow, OverlayOutcomeSink};
use crate::windows::settings::SettingsSection;
use crate::windows::update_dialog::BeforeInstallHook;

/// 隐藏主面板后、冻结屏幕前的等待时间：确保主面板已从屏幕上消失，不进入冻结帧。
pub const PANEL_HIDE_SETTLE: Duration = Duration::from_millis(120);

/// 单次截图会话的最长等待时间；超时按取消处理并释放会话。
pub const SCREENSHOT_SESSION_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// 截图流程状态。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotFlow {
    /// 空闲：可以接受新的截图请求。
    #[default]
    Idle,
    /// 已接受请求，正在检查模型与冻结屏幕（尚未打开遮罩窗）。
    Preflight,
    /// 屏幕已冻结、遮罩窗已打开，等待用户选区。
    Selecting {
        session_id: u64,
        /// 主面板是否由本流程隐藏（决定结束时是否恢复它）。
        restore_panel: bool,
    },
    /// 选区已确认，正在裁剪并写入历史。
    Finishing { session_id: u64 },
}

/// 输入给截图流程状态机的事件。
#[derive(Debug, Clone, PartialEq)]
pub enum FlowInput {
    StartRequested,
    ModelsReady,
    ModelsMissing,
    Frozen {
        session_id: u64,
        restore_panel: bool,
    },
    /// 冻结失败。`restore_panel` 表示主面板由本流程隐藏，需要恢复。
    FreezeFailed {
        restore_panel: bool,
    },
    SelectionConfirmed,
    SelectionCancelled,
    TimedOut,
    CropDone,
    CropFailed,
}

/// 状态机产出的效果；视图层按顺序执行。
#[derive(Debug, Clone, PartialEq)]
pub enum FlowEffect {
    None,
    CheckModels,
    HideMainPanel,
    Freeze,
    OpenOverlays,
    ShowSettingsOcr,
    RestoreMainPanel,
    CloseOverlays,
    Crop,
    ReleaseSession,
    /// 向用户显示的错误文案（由视图层根据原因令牌生成）。
    ShowError(String),
}

/// 预检结论：按用户选中的识别引擎决定能否开始截图。
///
/// - 本地引擎：需要本地模型已安装；
/// - OpenAI 兼容引擎：只需有可用的接口配置，云端识别不需要本地模型；
/// - Manga-OCR：本版本尚未接入，按「未就绪」处理，由设置页承接。
///
/// 纯函数，不做 I/O；就绪与否由调用方查明后传入。
pub fn preflight_verdict(
    engine: OcrEngine,
    cloud_configured: bool,
    local_models_installed: bool,
) -> FlowInput {
    let ready = match engine {
        OcrEngine::Local => local_models_installed,
        OcrEngine::Openai => cloud_configured,
        OcrEngine::Manga => false,
    };
    if ready {
        FlowInput::ModelsReady
    } else {
        FlowInput::ModelsMissing
    }
}

/// 截图流程的纯状态机：根据当前状态与输入更新状态，并返回应按顺序执行的效果。
///
/// 不做任何 I/O，也不拼接文案（`ShowError` 的文案由视图层填充）；效果由
/// [`ScreenshotFlowView`] 执行。未列出的「状态 + 输入」组合一律忽略并返回空。
pub fn reduce_screenshot_flow(state: &mut ScreenshotFlow, input: FlowInput) -> Vec<FlowEffect> {
    match *state {
        ScreenshotFlow::Idle => match input {
            // 进行中（预检、等待选区或正在裁剪）时重复的快捷键请求直接忽略
            FlowInput::StartRequested => {
                *state = ScreenshotFlow::Preflight;
                vec![FlowEffect::CheckModels]
            }
            _ => vec![],
        },
        ScreenshotFlow::Preflight => match input {
            FlowInput::ModelsMissing => {
                *state = ScreenshotFlow::Idle;
                vec![FlowEffect::ShowSettingsOcr]
            }
            FlowInput::ModelsReady => vec![FlowEffect::HideMainPanel, FlowEffect::Freeze],
            FlowInput::Frozen {
                session_id,
                restore_panel,
            } => {
                *state = ScreenshotFlow::Selecting {
                    session_id,
                    restore_panel,
                };
                vec![FlowEffect::OpenOverlays]
            }
            FlowInput::FreezeFailed { restore_panel } => {
                *state = ScreenshotFlow::Idle;
                if restore_panel {
                    vec![FlowEffect::RestoreMainPanel]
                } else {
                    vec![]
                }
            }
            _ => vec![],
        },
        ScreenshotFlow::Selecting {
            session_id,
            restore_panel,
        } => match input {
            FlowInput::SelectionConfirmed => {
                *state = ScreenshotFlow::Finishing { session_id };
                vec![FlowEffect::CloseOverlays, FlowEffect::Crop]
            }
            FlowInput::SelectionCancelled | FlowInput::TimedOut => {
                *state = ScreenshotFlow::Idle;
                let mut effects = vec![FlowEffect::CloseOverlays, FlowEffect::ReleaseSession];
                if restore_panel {
                    effects.push(FlowEffect::RestoreMainPanel);
                }
                effects
            }
            _ => vec![],
        },
        ScreenshotFlow::Finishing { .. } => match input {
            FlowInput::CropDone => {
                *state = ScreenshotFlow::Idle;
                vec![]
            }
            // 裁剪失败时会话仍被持有，必须显式释放；错误文案由视图层填充
            FlowInput::CropFailed => {
                *state = ScreenshotFlow::Idle;
                vec![
                    FlowEffect::ReleaseSession,
                    FlowEffect::ShowError(String::new()),
                ]
            }
            _ => vec![],
        },
    }
}

/// 遮罩窗失活后的宽限时间：宽限内没有任一遮罩窗重新获得激活才按取消收尾。
///
/// 只在至少一扇遮罩窗曾经处于激活状态之后才启用：遮罩窗可能始终得不到系统焦点
/// （Windows 可能拒绝前台激活），这时流程不得自行结束，由 [`SCREENSHOT_SESSION_TIMEOUT`]
/// 兜底，期间鼠标拖拽选区照常可用。
///
/// 多显示器下每块屏一扇遮罩窗，焦点在遮罩之间转移时「上一扇失活」可能先于
/// 「下一扇激活」到达；没有这段宽限会把正常的焦点转移误判为取消。
const OVERLAY_DEACTIVATE_GRACE: Duration = Duration::from_millis(250);

/// 截图错误原因令牌对应的用户可读文案（视图层使用；状态机不拼接文案）。
pub fn capture_error_message(reason: &str) -> String {
    match reason {
        "permission_denied" => "没有屏幕录制权限，请在系统设置中允许后重试",
        "no_displays" => "未检测到可截图的显示器",
        "display_topology_changed" => "显示器布局已变化，请重试",
        "concurrent_session_active" => "已有进行中的截图会话，请重试",
        "unsupported_platform" => "当前平台暂不支持截图识别",
        _ => "截图失败，请重试",
    }
    .to_string()
}

/// 结果窗交接点：收到本次触发时的最新设置、已写入历史的图片片段与 PNG 字节后打开结果窗并开始识别。
///
/// 设置由流程在每次触发前刷新，所以同一次运行中在设置页切换引擎会立即生效；
/// 这里传入的是脱敏设置，不含任何密钥（识别所需的密钥由后台线程自行读取）。
pub type OcrResultOpener = Rc<dyn Fn(&mut App, &AppSettings, ClipItem, Vec<u8>)>;

/// 错误展示交接点：截图/裁剪失败时打开结果窗并直接显示错误文案。
pub type OcrErrorOpener = Rc<dyn Fn(&mut App, String)>;

/// 一块显示器在虚拟桌面上的逻辑矩形（逻辑像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// 一块显示器匹配到的冻结帧下标；没有匹配帧的显示器不打开遮罩窗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPlan {
    /// 本流程冻结帧列表中的下标。
    pub frame_index: usize,
}

/// 显示器逻辑矩形与帧的逻辑矩形允许的误差（逻辑像素）。
const DISPLAY_MATCH_TOLERANCE: f32 = 2.0;

/// 为每块显示器匹配一帧冻结帧，返回与 `displays` 等长的列表；`None` 表示该显示器没有匹配帧。
///
/// 帧的逻辑原点 = 物理原点 ÷ 缩放，逻辑尺寸 = 物理尺寸 ÷ 缩放，均由帧自身给出，
/// 因此混合 DPI 的多屏也能正确对应，且不依赖任何窗口。显示器原点与尺寸都在误差内
/// 才算命中；同一帧只分配给第一块命中的显示器。没有匹配帧的显示器不打开遮罩窗。
fn plan_overlays(frames: &[&DisplayFrame], displays: &[DisplayRect]) -> Vec<Option<OverlayPlan>> {
    let mut used = vec![false; frames.len()];
    displays
        .iter()
        .map(|display| {
            let index = frames
                .iter()
                .enumerate()
                .position(|(index, frame)| !used[index] && frame_covers_display(frame, display))?;
            used[index] = true;
            Some(OverlayPlan { frame_index: index })
        })
        .collect()
}

/// 帧的逻辑矩形是否与显示器逻辑矩形在误差内重合。
fn frame_covers_display(frame: &DisplayFrame, display: &DisplayRect) -> bool {
    if !(frame.scale_factor.is_finite() && frame.scale_factor > 0.1) {
        return false;
    }
    let scale = frame.scale_factor as f32;
    let near = |a: f32, b: f32| (a - b).abs() <= DISPLAY_MATCH_TOLERANCE;
    near(frame.physical_origin.0 as f32 / scale, display.left)
        && near(frame.physical_origin.1 as f32 / scale, display.top)
        && near(frame.physical_size.0 as f32 / scale, display.width)
        && near(frame.physical_size.1 as f32 / scale, display.height)
}

/// 一扇遮罩窗上报的结果（已带上匹配帧的显示器 id）。
enum PendingOutcome {
    Confirmed(LogicalSelection),
    Cancelled,
}

/// 截图流程视图：持有流程状态并执行状态机产出的效果。
///
/// 本视图不渲染界面，仅作为 GPUI 实体在主线程上编排各步骤；全部阻塞工作经
/// `UiTask` 在后台完成，取消会话只使用异步形式。
pub struct ScreenshotFlowView {
    /// 当前流程状态（只读供调用方与测试查看）。
    pub state: ScreenshotFlow,
    commands: AppCommands,
    ocr_mode: OcrMode,
    /// 用户选中的识别引擎（每次触发前从设置刷新）。
    ocr_engine: OcrEngine,
    /// OpenAI 兼容接口是否已配置（每次触发前从设置刷新；不含任何密钥）。
    cloud_configured: bool,
    /// 本次触发时的最新脱敏设置，打开结果窗时交给它使用。
    latest_settings: AppSettings,
    before_install_hook: Option<BeforeInstallHook>,
    hide_main_panel: Rc<dyn Fn(&mut App) -> bool>,
    restore_main_panel: Rc<dyn Fn(&mut App)>,
    open_result: OcrResultOpener,
    /// 截图/裁剪失败时的错误展示入口；未设置时只记录 `last_error`（测试用）。
    error_opener: Option<OcrErrorOpener>,
    /// 最近一次给用户显示的错误文案（测试与调试查看；不含任何图像或识别内容）。
    pub last_error: Option<String>,
    /// 主面板是否由本流程隐藏（`HideMainPanel` 的结果，冻结成功前暂存）。
    restore_panel: bool,
    /// 当前会话的冻结帧（打开遮罩窗时消费）。
    frames: Option<Vec<Arc<DisplayFrame>>>,
    /// 用户已确认、等待裁剪的选区（`Crop` 执行时消费）。
    pending_selection: Option<LogicalSelection>,
    /// 裁剪阶段待显示的错误文案（`ShowError` 执行时消费）。
    crop_error: Option<String>,
    /// 本流程打开的全部遮罩窗；任一遮罩给出结果后整体关闭。
    overlays: Vec<WindowHandle<OcrOverlayWindow>>,
    /// 遮罩窗激活状态订阅：随流程存活，持续提供「焦点丢失即取消」兜底。
    activation_subscriptions: Vec<Subscription>,
    /// 会话超时定时器；离开 `Selecting` 时丢弃即取消。
    timeout_task: Option<Task<()>>,
    /// 遮罩全部失活后的宽限定时器；宽限内有遮罩窗重新激活或离开 `Selecting` 时丢弃。
    deactivate_task: Option<Task<()>>,
    /// 是否已有遮罩窗被观察到处于激活状态；在此之前失活事件不作为取消依据。
    activated_once: bool,
}

impl ScreenshotFlowView {
    /// 创建截图流程视图。
    ///
    /// - `hide_main_panel` 返回是否确实关掉了一个打开着的主面板，该值成为 `restore_panel`；
    /// - `restore_main_panel` 仅在 `restore_panel` 为真时被调用；
    /// - `open_result` 在截图写入历史后被调用，负责打开结果窗并开始识别。
    pub fn new(
        commands: AppCommands,
        settings: AppSettings,
        before_install_hook: Option<BeforeInstallHook>,
        hide_main_panel: Rc<dyn Fn(&mut App) -> bool>,
        restore_main_panel: Rc<dyn Fn(&mut App)>,
        open_result: OcrResultOpener,
    ) -> Self {
        Self {
            state: ScreenshotFlow::Idle,
            commands,
            ocr_mode: settings.ocr_mode,
            ocr_engine: settings.ocr_engine,
            cloud_configured: settings.cloud_ocr.configured,
            latest_settings: settings,
            before_install_hook,
            hide_main_panel,
            restore_main_panel,
            open_result,
            error_opener: None,
            last_error: None,
            restore_panel: false,
            frames: None,
            pending_selection: None,
            crop_error: None,
            overlays: Vec::new(),
            activation_subscriptions: Vec::new(),
            timeout_task: None,
            deactivate_task: None,
            activated_once: false,
        }
    }

    /// 设置错误展示入口（生产接线使用；缺模型走设置窗，不经这里）。
    pub fn set_error_opener(&mut self, opener: OcrErrorOpener) {
        self.error_opener = Some(opener);
    }

    /// 在下一次触发前同步设置：本地精度、选中的识别引擎与云端接口是否已配置。
    /// 只读取脱敏设置，不接触任何密钥。
    pub fn apply_settings(&mut self, settings: &AppSettings) {
        self.ocr_mode = settings.ocr_mode;
        self.ocr_engine = settings.ocr_engine;
        self.cloud_configured = settings.cloud_ocr.configured;
        self.latest_settings = settings.clone();
    }

    /// 处理一个流程输入：先经状态机得到效果，再按顺序执行。
    ///
    /// 状态机在产出效果的同时就已更新状态，所以执行所需的事实（会话 id）在归约前读出。
    fn dispatch(&mut self, input: FlowInput, cx: &mut Context<Self>) {
        let session_id = self.session_id();
        let effects = reduce_screenshot_flow(&mut self.state, input);
        for effect in effects {
            self.run_effect(effect, session_id, cx);
        }
    }

    /// 当前流程持有的截图会话 id（空闲与预检阶段没有会话）。
    fn session_id(&self) -> Option<u64> {
        match self.state {
            ScreenshotFlow::Selecting { session_id, .. }
            | ScreenshotFlow::Finishing { session_id } => Some(session_id),
            ScreenshotFlow::Idle | ScreenshotFlow::Preflight => None,
        }
    }

    fn run_effect(&mut self, effect: FlowEffect, session_id: Option<u64>, cx: &mut Context<Self>) {
        match effect {
            FlowEffect::None => {}
            FlowEffect::CheckModels => {
                // 按选中的引擎预检：云端引擎不依赖本地模型，所以只在本地引擎下才查模型。
                let engine = self.ocr_engine;
                let cloud_configured = self.cloud_configured;
                let task = self.commands.ocr_model_status(self.ocr_mode);
                cx.spawn(async move |this, cx| {
                    let local_installed = matches!(task.await, Ok(status) if status.installed);
                    let input = preflight_verdict(engine, cloud_configured, local_installed);
                    let _ = this.update(cx, |view, cx| view.dispatch(input, cx));
                })
                .detach();
            }
            FlowEffect::HideMainPanel => {
                // 该返回值决定流程结束时是否恢复主面板
                self.restore_panel = (self.hide_main_panel)(cx);
            }
            FlowEffect::Freeze => {
                // 主面板隐藏后稍等片刻再冻结，确保它不在冻结帧里
                let commands = self.commands.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PANEL_HIDE_SETTLE).await;
                    let begin = commands.begin_screenshot().await;
                    let _ = this.update(cx, |view, cx| view.on_frozen(begin, cx));
                })
                .detach();
            }
            FlowEffect::OpenOverlays => self.open_overlays(cx),
            FlowEffect::ShowSettingsOcr => {
                let _ = open_settings_window_at(
                    cx,
                    Some(self.commands.clone()),
                    self.before_install_hook.clone(),
                    SettingsSection::Ocr,
                );
            }
            FlowEffect::RestoreMainPanel => (self.restore_main_panel)(cx),
            FlowEffect::CloseOverlays => self.close_overlays(cx),
            FlowEffect::Crop => {
                // 确认选区时必然已记录待裁剪选区与会话
                if let (Some(session_id), Some(selection)) =
                    (session_id, self.pending_selection.take())
                {
                    let task = self.commands.crop_screenshot(session_id, selection);
                    cx.spawn(async move |this, cx| {
                        // 成功：会话已被裁剪释放；失败：会话仍在，由 CropFailed 释放
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| view.on_cropped(outcome, cx));
                    })
                    .detach();
                }
            }
            FlowEffect::ReleaseSession => {
                // 只用异步形式：不在 GPUI 主线程同步抢截图会话锁。
                // 已知会话 id 时精确释放，否则退回释放当前活动会话。
                let task = match session_id {
                    Some(session_id) => self.commands.cancel_screenshot_async(session_id),
                    None => self.commands.cancel_active_screenshot_async(),
                };
                // 任务在独立线程上执行；这里只保证它被驱动到完成，结果无需处理
                cx.spawn(async move |_this, _cx| {
                    let _ = task.await;
                })
                .detach();
            }
            // 状态机不拼接文案：空占位由视图层用裁剪阶段记录的原因填充
            FlowEffect::ShowError(text) => {
                let message = if text.is_empty() {
                    self.crop_error
                        .take()
                        .unwrap_or_else(|| "截图失败，请重试".to_string())
                } else {
                    text
                };
                self.last_error = Some(message.clone());
                if let Some(opener) = &self.error_opener {
                    opener(cx, message);
                }
            }
        }
    }

    /// 裁剪结果：成功则把截图写入历史并交接结果窗，随后经状态机回到空闲。
    fn on_cropped(&mut self, outcome: Result<ScreenshotCrop, AppError>, cx: &mut Context<Self>) {
        match outcome {
            Ok(crop) => {
                let task = self.commands.insert_image_clip(
                    crop.png.clone(),
                    crop.rect.width,
                    crop.rect.height,
                );
                let open_result = self.open_result.clone();
                let settings = self.latest_settings.clone();
                let png = crop.png;
                cx.spawn(async move |this, cx| {
                    let inserted = task.await;
                    let _ = this.update(cx, |view, cx| match inserted {
                        Ok(clip) => {
                            (open_result)(cx, &settings, clip, png);
                            view.dispatch(FlowInput::CropDone, cx);
                        }
                        Err(_) => view.dispatch_crop_failed(cx),
                    });
                })
                .detach();
            }
            Err(err) => {
                self.crop_error = Some(capture_error_message(
                    capture_error_reason_of(&err).unwrap_or_default(),
                ));
                self.dispatch(FlowInput::CropFailed, cx);
            }
        }
    }

    /// 冻结结果：成功则经状态机打开遮罩窗；失败则收尾并按需恢复主面板。
    fn on_frozen(&mut self, begin: Result<ScreenshotBegin, AppError>, cx: &mut Context<Self>) {
        match begin {
            Ok(begin) => {
                self.frames = Some(begin.frames);
                self.dispatch(
                    FlowInput::Frozen {
                        session_id: begin.session_id,
                        restore_panel: self.restore_panel,
                    },
                    cx,
                );
            }
            Err(err) => self.on_freeze_failed(err, cx),
        }
    }

    /// 冻结失败：孤儿会话（并发冲突）先异步收回，再经状态机恢复主面板（若由本流程隐藏）。
    fn on_freeze_failed(&mut self, err: AppError, cx: &mut Context<Self>) {
        let message = capture_error_message(capture_error_reason_of(&err).unwrap_or_default());
        self.last_error = Some(message.clone());
        // 冻结失败的效果序列只有 RestoreMainPanel（没有 ShowError），错误在这里直接展示
        if let Some(opener) = &self.error_opener {
            opener(cx, message);
        }
        let restore_panel = self.restore_panel;
        if capture_error_reason_of(&err) == Some("concurrent_session_active") {
            let commands = self.commands.clone();
            cx.spawn(async move |this, cx| {
                // 排队等在途的冻结结束后释放孤儿会话，不阻塞主线程
                let _ = commands.cancel_active_screenshot_async().await;
                let _ = this.update(cx, |view, cx| {
                    view.dispatch(FlowInput::FreezeFailed { restore_panel }, cx)
                });
            })
            .detach();
        } else {
            self.dispatch(FlowInput::FreezeFailed { restore_panel }, cx);
        }
    }

    /// 每块显示器打开一扇遮罩窗；仅在全部帧冻结完成后调用。
    ///
    /// 遮罩窗不保证获得系统键盘焦点，因此除 Esc 外还监听每扇窗的激活状态：
    /// 选区期间任一遮罩失活即视为取消。
    fn open_overlays(&mut self, cx: &mut Context<Self>) {
        let Some(frames) = self.frames.take() else {
            // 没有帧却进入选区态：按取消收尾，避免会话悬空
            self.dispatch(FlowInput::SelectionCancelled, cx);
            return;
        };
        let displays = cx.displays();
        let rects: Vec<DisplayRect> = displays
            .iter()
            .map(|display| {
                let bounds = display.bounds();
                DisplayRect {
                    left: f32::from(bounds.origin.x),
                    top: f32::from(bounds.origin.y),
                    width: f32::from(bounds.size.width),
                    height: f32::from(bounds.size.height),
                }
            })
            .collect();
        let refs: Vec<&DisplayFrame> = frames.iter().map(|frame| &**frame).collect();
        let plan = plan_overlays(&refs, &rects);
        let flow = cx.entity();
        let async_cx = cx.to_async();
        for (display, plan) in displays.iter().zip(plan) {
            let Some(plan) = plan else {
                // 没有匹配帧的显示器不打开遮罩窗
                continue;
            };
            let Some(frame) = frames.get(plan.frame_index) else {
                continue;
            };
            let image = frame_to_render_image(frame);
            let sink = Self::outcome_sink(async_cx.clone(), flow.downgrade(), Arc::clone(frame));
            let Some(handle) =
                open_overlay_window(cx, display.bounds(), Some(display.id()), Some(image), sink)
            else {
                continue;
            };
            // 观察者只能在遮罩窗自己的上下文里注册；订阅由本流程持有，随遮罩关闭一并丢弃。
            // 回调发生在遮罩实体的更新之内，不能再同步更新流程实体（会重复借用 App），
            // 因此经前台任务转到之后的轮回调流程。
            let activation = handle.update(cx, |_, window, overlay_cx| {
                let async_cx = overlay_cx.to_async();
                let flow = flow.downgrade();
                // 回调只转交「激活状态已变化」，是否取消由流程结合全部遮罩窗的状态判断。
                overlay_cx.observe_window_activation(window, move |_, _, _| {
                    let flow = flow.clone();
                    let task = async_cx.spawn(async move |cx| {
                        let _ = cx.update(|app| {
                            flow.update(app, |view, cx| view.on_overlay_activation_changed(cx))
                                .ok()
                        });
                    });
                    task.detach();
                })
            });
            match activation {
                Ok(subscription) => self.activation_subscriptions.push(subscription),
                Err(_) => {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                    continue;
                }
            }
            self.overlays.push(handle);
        }
        if self.overlays.is_empty() {
            // 没有可用的遮罩窗（显示器布局已变化）：按取消收尾
            self.dispatch(FlowInput::SelectionCancelled, cx);
        } else {
            self.start_timeout(cx);
        }
    }

    /// 为一扇遮罩窗构造结果回调：回调里没有 `App`，经捕获的异步上下文转交流程实体。
    fn outcome_sink(
        async_cx: AsyncApp,
        flow: WeakEntity<Self>,
        frame: Arc<DisplayFrame>,
    ) -> OverlayOutcomeSink {
        Rc::new(move |outcome| {
            let input = match outcome {
                OverlayOutcome::Confirm(rect) => PendingOutcome::Confirmed(LogicalSelection {
                    // 必须用匹配到的帧的字符串 id，而不是 GPUI 显示器编号
                    display_id: frame.display_id.clone(),
                    left: f64::from(rect.left),
                    top: f64::from(rect.top),
                    width: f64::from(rect.width),
                    height: f64::from(rect.height),
                }),
                OverlayOutcome::Cancel => PendingOutcome::Cancelled,
            };
            // sink 在遮罩实体的更新之内被调用，不能再同步更新流程实体（会重复借用 App），
            // 经前台任务转到之后的轮回调流程。
            let flow = flow.clone();
            let task = async_cx.spawn(async move |cx| {
                let _ = cx.update(|app| {
                    flow.update(app, |view, cx| view.on_overlay_outcome(input, cx))
                        .ok()
                });
            });
            task.detach();
        })
    }

    /// 一扇遮罩窗给出了结果：只在选区期间处理；确认则记录选区并裁剪。
    fn on_overlay_outcome(&mut self, outcome: PendingOutcome, cx: &mut Context<Self>) {
        if !matches!(self.state, ScreenshotFlow::Selecting { .. }) {
            // 已被其他遮罩或超时结束：忽略迟到的结果
            return;
        }
        match outcome {
            PendingOutcome::Confirmed(selection) => {
                self.pending_selection = Some(selection);
                self.dispatch(FlowInput::SelectionConfirmed, cx);
            }
            PendingOutcome::Cancelled => self.dispatch(FlowInput::SelectionCancelled, cx),
        }
    }

    /// 某扇遮罩窗的激活状态变化：选区期间据此判断焦点是否已完全离开遮罩。
    ///
    /// 只在曾有遮罩窗处于激活状态之后才生效（见 [`Self::activated_once`]）：
    /// 只要还有一扇遮罩窗处于激活状态就继续等待；此后全部失活时启动宽限定时器，
    /// 宽限内没有任何遮罩窗重新激活才按取消收尾（见 [`OVERLAY_DEACTIVATE_GRACE`]）。
    /// 调用时已不在任何窗口的更新之内。
    fn on_overlay_activation_changed(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, ScreenshotFlow::Selecting { .. }) {
            return;
        }
        let any_active = self.overlays.iter().any(|handle| {
            handle
                .update(cx, |_, window, _| window.is_window_active())
                .unwrap_or(false)
        });
        if any_active {
            self.activated_once = true;
            self.deactivate_task = None;
            return;
        }
        // 从未有遮罩窗被激活：观察者注册时的首次回调、以及迟到的激活之前，
        // 都不代表「焦点离开遮罩」，不得据此结束流程
        if !self.activated_once {
            return;
        }
        if self.deactivate_task.is_some() {
            return;
        }
        self.deactivate_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(OVERLAY_DEACTIVATE_GRACE)
                .await;
            let _ = this.update(cx, |view, cx| {
                // 定时器未被丢弃：宽限内没有任何遮罩窗重新激活
                view.deactivate_task = None;
                view.dispatch(FlowInput::SelectionCancelled, cx)
            });
        }));
    }

    /// 关闭本流程打开的全部遮罩窗，并丢弃激活订阅与超时定时器。
    fn close_overlays(&mut self, cx: &mut Context<Self>) {
        self.timeout_task = None;
        self.deactivate_task = None;
        self.activated_once = false;
        self.activation_subscriptions.clear();
        for handle in self.overlays.drain(..) {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// 启动会话超时定时器；超时按取消处理并释放会话。
    fn start_timeout(&mut self, cx: &mut Context<Self>) {
        self.timeout_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(SCREENSHOT_SESSION_TIMEOUT)
                .await;
            let _ = this.update(cx, |view, cx| view.dispatch(FlowInput::TimedOut, cx));
        }));
    }

    /// 截图已裁剪但写入历史失败：会话已在裁剪时释放，这里只需提示并回到空闲。
    fn dispatch_crop_failed(&mut self, cx: &mut Context<Self>) {
        self.crop_error = Some("截图保存失败，请重试".to_string());
        self.dispatch(FlowInput::CropFailed, cx);
    }
}

/// 启动一次截图 OCR 流程（由截图快捷键触发）。
///
/// 流程进行中时重复触发会被状态机忽略，因此可以安全地连按快捷键。
pub fn start_screenshot_ocr(cx: &mut App, flow: &Entity<ScreenshotFlowView>) {
    flow.update(cx, |view, cx| view.dispatch(FlowInput::StartRequested, cx));
}

/// 截图热键入口：按平台把一次 OCR 热键触发路由到对应效果。
///
/// Windows 上启动截图流程；其他平台截图捕获尚未实现，打开结果窗并显示不可用提示。
#[cfg(target_os = "windows")]
pub fn trigger_screenshot_ocr(
    cx: &mut App,
    flow: &Entity<ScreenshotFlowView>,
    commands: &AppCommands,
    settings: &AppSettings,
    before_install_hook: Option<BeforeInstallHook>,
) {
    // Windows 平台走完整截图流程；`settings` 仅非 Windows 分支使用
    let _ = (settings, before_install_hook);
    // 每次触发前从存储刷新 OCR 模式，让设置里的模式变更在下一次触发即生效，
    // 无需重建流程实体；读取失败则沿用流程当前模式。
    let snapshot = commands.snapshot();
    let flow = flow.clone();
    cx.spawn(async move |cx| {
        let settings = snapshot.await.ok().map(|snap| snap.settings);
        let _ = cx.update(|cx| {
            flow.update(cx, |view, _cx| {
                if let Some(settings) = settings {
                    view.apply_settings(&settings);
                }
            });
            start_screenshot_ocr(cx, &flow);
        });
    })
    .detach();
}

/// 截图热键入口（非 Windows）：截图捕获尚未落地，打开结果窗提示不可用。
#[cfg(not(target_os = "windows"))]
pub fn trigger_screenshot_ocr(
    cx: &mut App,
    _flow: &Entity<ScreenshotFlowView>,
    commands: &AppCommands,
    settings: &AppSettings,
    before_install_hook: Option<BeforeInstallHook>,
) {
    if let Some(handle) =
        open_ocr_result_window(cx, commands.clone(), settings.clone(), before_install_hook)
    {
        let message = screenshot_unavailable_message(settings);
        let _ = handle.update(cx, |view, _window, cx| view.show_error(message, cx));
    }
}

/// 非 Windows 平台的「截图 OCR 不可用」提示，跟随应用语言。
pub fn screenshot_unavailable_message(settings: &AppSettings) -> String {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);
    if zh {
        "macOS 截图 OCR 将在后续版本提供".to_string()
    } else {
        "Screenshot OCR on macOS will be available in a future release".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reduce(state: &mut ScreenshotFlow, input: FlowInput) -> Vec<FlowEffect> {
        reduce_screenshot_flow(state, input)
    }

    /// 云端引擎只看接口配置：已配置即可截图，本地模型装没装都无关。
    #[test]
    fn preflight_cloud_engine_depends_only_on_cloud_configuration() {
        assert_eq!(
            preflight_verdict(OcrEngine::Openai, true, false),
            FlowInput::ModelsReady
        );
        assert_eq!(
            preflight_verdict(OcrEngine::Openai, true, true),
            FlowInput::ModelsReady
        );
        assert_eq!(
            preflight_verdict(OcrEngine::Openai, false, true),
            FlowInput::ModelsMissing,
            "云端接口未配置时即使本地模型已安装也不得用错引擎识别"
        );
    }

    /// 本地引擎只看本地模型：接口配置与否都无关。
    #[test]
    fn preflight_local_engine_depends_only_on_local_models() {
        assert_eq!(
            preflight_verdict(OcrEngine::Local, true, true),
            FlowInput::ModelsReady
        );
        assert_eq!(
            preflight_verdict(OcrEngine::Local, true, false),
            FlowInput::ModelsMissing
        );
        assert_eq!(
            preflight_verdict(OcrEngine::Local, false, true),
            FlowInput::ModelsReady
        );
    }

    /// Manga-OCR 本版本尚未接入：一律未就绪，交由设置页承接。
    #[test]
    fn preflight_manga_engine_is_never_ready() {
        assert_eq!(
            preflight_verdict(OcrEngine::Manga, true, true),
            FlowInput::ModelsMissing
        );
    }

    #[test]
    fn start_while_selecting_is_ignored() {
        let mut state = ScreenshotFlow::Selecting {
            session_id: 1,
            restore_panel: true,
        };
        assert_eq!(reduce(&mut state, FlowInput::StartRequested), vec![]);
        assert_eq!(
            state,
            ScreenshotFlow::Selecting {
                session_id: 1,
                restore_panel: true
            }
        );
    }

    #[test]
    fn start_from_idle_checks_models() {
        let mut state = ScreenshotFlow::Idle;
        assert_eq!(
            reduce(&mut state, FlowInput::StartRequested),
            vec![FlowEffect::CheckModels]
        );
        assert_eq!(state, ScreenshotFlow::Preflight);
    }

    #[test]
    fn missing_models_opens_settings_and_returns_idle() {
        let mut state = ScreenshotFlow::Preflight;
        assert_eq!(
            reduce(&mut state, FlowInput::ModelsMissing),
            vec![FlowEffect::ShowSettingsOcr]
        );
        assert_eq!(state, ScreenshotFlow::Idle);
    }

    #[test]
    fn models_ready_hides_panel_then_freezes() {
        let mut state = ScreenshotFlow::Preflight;
        assert_eq!(
            reduce(&mut state, FlowInput::ModelsReady),
            vec![FlowEffect::HideMainPanel, FlowEffect::Freeze]
        );
        assert_eq!(state, ScreenshotFlow::Preflight);
    }

    #[test]
    fn frozen_opens_overlays() {
        let mut state = ScreenshotFlow::Preflight;
        assert_eq!(
            reduce(
                &mut state,
                FlowInput::Frozen {
                    session_id: 3,
                    restore_panel: true,
                }
            ),
            vec![FlowEffect::OpenOverlays]
        );
        assert_eq!(
            state,
            ScreenshotFlow::Selecting {
                session_id: 3,
                restore_panel: true
            }
        );
    }

    #[test]
    fn freeze_failure_releases_and_restores_panel() {
        let mut state = ScreenshotFlow::Preflight;
        assert_eq!(
            reduce(
                &mut state,
                FlowInput::FreezeFailed {
                    restore_panel: true
                }
            ),
            vec![FlowEffect::RestoreMainPanel]
        );
        assert_eq!(state, ScreenshotFlow::Idle);
    }

    #[test]
    fn freeze_failure_keeps_panel_hidden_when_it_was_already_hidden() {
        let mut state = ScreenshotFlow::Preflight;
        assert_eq!(
            reduce(
                &mut state,
                FlowInput::FreezeFailed {
                    restore_panel: false
                }
            ),
            vec![]
        );
        assert_eq!(state, ScreenshotFlow::Idle);
    }

    #[test]
    fn confirmed_closes_overlays_and_crops() {
        let mut state = ScreenshotFlow::Selecting {
            session_id: 7,
            restore_panel: true,
        };
        assert_eq!(
            reduce(&mut state, FlowInput::SelectionConfirmed),
            vec![FlowEffect::CloseOverlays, FlowEffect::Crop]
        );
        assert_eq!(state, ScreenshotFlow::Finishing { session_id: 7 });
    }

    #[test]
    fn cancel_closes_overlays_and_restores_panel() {
        let mut state = ScreenshotFlow::Selecting {
            session_id: 7,
            restore_panel: true,
        };
        assert_eq!(
            reduce(&mut state, FlowInput::SelectionCancelled),
            vec![
                FlowEffect::CloseOverlays,
                FlowEffect::ReleaseSession,
                FlowEffect::RestoreMainPanel
            ]
        );
        assert_eq!(state, ScreenshotFlow::Idle);
    }

    #[test]
    fn cancel_keeps_panel_hidden_when_it_was_already_hidden() {
        let mut state = ScreenshotFlow::Selecting {
            session_id: 7,
            restore_panel: false,
        };
        let effects = reduce(&mut state, FlowInput::SelectionCancelled);
        assert_eq!(
            effects,
            vec![FlowEffect::CloseOverlays, FlowEffect::ReleaseSession]
        );
        assert!(!effects.contains(&FlowEffect::RestoreMainPanel));
        assert_eq!(state, ScreenshotFlow::Idle);
    }

    #[test]
    fn timeout_behaves_like_cancel() {
        let mut cancelled = ScreenshotFlow::Selecting {
            session_id: 7,
            restore_panel: true,
        };
        let mut timed_out = cancelled;
        assert_eq!(
            reduce(&mut timed_out, FlowInput::TimedOut),
            reduce(&mut cancelled, FlowInput::SelectionCancelled)
        );
        assert_eq!(timed_out, cancelled);
    }

    #[test]
    fn crop_done_returns_idle() {
        let mut state = ScreenshotFlow::Finishing { session_id: 7 };
        assert_eq!(reduce(&mut state, FlowInput::CropDone), vec![]);
        assert_eq!(state, ScreenshotFlow::Idle);
    }

    #[test]
    fn crop_failure_still_releases_the_session() {
        let mut state = ScreenshotFlow::Finishing { session_id: 7 };
        let effects = reduce(&mut state, FlowInput::CropFailed);
        assert!(effects.contains(&FlowEffect::ReleaseSession));
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, FlowEffect::ShowError(_))));
        assert_eq!(state, ScreenshotFlow::Idle);
    }

    fn frame(id: &str, origin: (i32, i32), scale: f64, size: (u32, u32)) -> DisplayFrame {
        DisplayFrame {
            display_id: id.to_string(),
            physical_origin: origin,
            physical_size: size,
            scale_factor: scale,
            immutable_pixels: Arc::new(Vec::new()),
        }
    }

    fn rect(left: f32, top: f32, width: f32, height: f32) -> DisplayRect {
        DisplayRect {
            left,
            top,
            width,
            height,
        }
    }

    #[test]
    fn plan_overlays_matches_each_display_to_its_frame() {
        // B：物理原点 (-2560, 120)、缩放 1.25 → 逻辑原点 (-2048, 96)，逻辑尺寸 2048x1152
        let frames = [
            frame("display-b", (-2560, 120), 1.25, (2560, 1440)),
            frame("display-a", (0, 0), 1.0, (1920, 1080)),
        ];
        let plans = plan_overlays(
            &frames.iter().collect::<Vec<_>>(),
            &[
                rect(0.0, 0.0, 1920.0, 1080.0),
                rect(-2048.0, 96.0, 2048.0, 1152.0),
                // 第三块屏没有对应帧：不得打开遮罩窗
                rect(1920.0, 0.0, 1280.0, 1024.0),
            ],
        );
        assert_eq!(
            plans,
            vec![
                Some(OverlayPlan { frame_index: 1 }),
                Some(OverlayPlan { frame_index: 0 }),
                None,
            ]
        );
    }

    #[test]
    fn plan_overlays_assigns_each_frame_at_most_once() {
        let frames = [frame("display-a", (0, 0), 1.0, (1920, 1080))];
        let plans = plan_overlays(
            &frames.iter().collect::<Vec<_>>(),
            &[
                rect(0.0, 0.0, 1920.0, 1080.0),
                rect(0.0, 0.0, 1920.0, 1080.0),
            ],
        );
        assert_eq!(plans, vec![Some(OverlayPlan { frame_index: 0 }), None]);
    }

    #[test]
    fn plan_overlays_ignores_frames_with_unusable_scale() {
        let frames = [frame("broken", (0, 0), 0.0, (1920, 1080))];
        assert_eq!(
            plan_overlays(
                &frames.iter().collect::<Vec<_>>(),
                &[rect(0.0, 0.0, 1920.0, 1080.0)]
            ),
            vec![None]
        );
    }

    #[test]
    fn capture_error_message_is_per_reason() {
        assert_eq!(
            capture_error_message("permission_denied"),
            "没有屏幕录制权限，请在系统设置中允许后重试"
        );
        assert_eq!(capture_error_message("unknown-token"), "截图失败，请重试");
    }

    #[test]
    fn unavailable_message_follows_language() {
        let mut settings = crate::windows::settings::default_masked_settings();
        settings.language = Language::ZhCn;
        assert_eq!(
            screenshot_unavailable_message(&settings),
            "macOS 截图 OCR 将在后续版本提供"
        );
        settings.language = Language::System;
        assert_eq!(
            screenshot_unavailable_message(&settings),
            "macOS 截图 OCR 将在后续版本提供"
        );
        settings.language = Language::En;
        assert_eq!(
            screenshot_unavailable_message(&settings),
            "Screenshot OCR on macOS will be available in a future release"
        );
    }
}
