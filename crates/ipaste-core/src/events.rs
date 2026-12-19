//! 核心类型化事件契约（供 GPUI 订阅与旧壳适配器转换）。
//!
//! 队列背压语义（设计稿 §3、Foundation Task 8）：
//! - 列表刷新与下载进度属于可合并事件（`is_coalescable() == true`），满队时允许覆盖合并；
//! - 配对审批请求、保存结果与错误属于不可丢失事件（`is_coalescable() == false`），
//!   满队时绝不得静默丢弃。

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::model::{AppSettings, ClipItem, ClipPage, PasteResult};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppEvent {
    /// 后台捕获到新剪贴板条目。
    ClipboardCaptured { clip: ClipItem, total_count: usize },
    /// 列表需要刷新（可合并）。
    ListRefreshRequested { generation: u64 },
    /// 命令请求返回分页结果（带 request_id 防迟到覆盖）。
    HistoryPageLoaded { request_id: u64, page: ClipPage },
    /// 设置变更通知（已脱敏）。
    SettingsUpdated { settings: AppSettings },
    /// 粘贴执行结果（不可丢弃）。
    PasteCompleted {
        request_id: u64,
        result: PasteResult,
    },
    /// 模型下载/安装进度（可合并）。
    ProgressUpdated { task: String, percent: u8 },
    /// 配对审批请求（不可静默丢弃）。
    PairApprovalRequired {
        peer_id: String,
        device_name: String,
    },
    /// 领域/服务级错误（不可静默丢弃）。
    ErrorRaised {
        request_id: Option<u64>,
        code: String,
        message: String,
    },
}

impl AppEvent {
    pub fn from_error(request_id: Option<u64>, err: &AppError) -> Self {
        Self::ErrorRaised {
            request_id,
            code: err.code().to_string(),
            message: err.to_string(),
        }
    }

    /// 区分可合并事件（列表刷新/进度）与不可丢弃事件（配对审批/错误/粘贴结果）。
    pub fn is_coalescable(&self) -> bool {
        matches!(
            self,
            AppEvent::ListRefreshRequested { .. } | AppEvent::ProgressUpdated { .. }
        )
    }
}
