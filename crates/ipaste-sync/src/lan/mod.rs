//! 跨设备局域网同步（协议 v6，iroh QUIC 承担传输加密，UDP 负责局域网发现）。
//!
//! 本目录与旧 Tauri 版 `src-tauri/src/lan_sync` 同源：线格式、设备身份与配对记录
//! 完全一致，两版应用可以互通。Tauri 命令层与窗口相关代码没有搬过来，由宿主应用
//! 通过 [`LanEventSink`] 和 [`DeviceLinkRegistry`] 自行接线。

pub mod autopush;
pub mod discovery;
pub mod frame;
pub mod identity;
pub mod image;
#[cfg(test)]
mod integration_tests;
pub mod pair_guard;
pub mod protocol;
pub mod registry;
pub mod session;
#[cfg(test)]
mod test_support;
pub mod ticket;

use serde::{Deserialize, Serialize};

pub use registry::DeviceLinkRegistry;
pub use session::fingerprint_hex;

/// 从端点 ID 的十六进制文本算出界面显示用的指纹（前 4 字节，8 个字符）。
/// 对方设备屏幕上显示的就是这个值，用于配对时人工核对。
pub fn fingerprint_of_endpoint(endpoint_id_hex: &str) -> Option<String> {
    let bytes = registry::endpoint_id_from_hex(endpoint_id_hex)?;
    Some(fingerprint_hex(bytes.as_bytes()))
}

/// 锁中毒（持锁线程 panic）时取回内部值继续运行：这些锁保护的都是在内存中的
/// 容器，拒绝访问只会让同步从此瘫痪，并不能挽回什么。`name` 用于日志定位。
pub(crate) trait LockRecover<T> {
    fn lock_recover(&self, name: &str) -> std::sync::MutexGuard<'_, T>;
}

impl<T> LockRecover<T> for std::sync::Mutex<T> {
    fn lock_recover(&self, name: &str) -> std::sync::MutexGuard<'_, T> {
        match self.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                eprintln!("[lan-sync] {name} 互斥锁中毒，已取回内部值继续运行");
                poisoned.into_inner()
            }
        }
    }
}

/// 让存储层的 `AppError` 一行转成传输层通用的 `String` 错误。
pub(crate) trait AppErrorExt<T> {
    fn e(self) -> Result<T, String>;
}

impl<T> AppErrorExt<T> for Result<T, ipaste_core::error::AppError> {
    fn e(self) -> Result<T, String> {
        self.map_err(|e| e.to_string())
    }
}

/// 事件出口抽象：传输层只上报「事件名 + JSON payload」，不依赖任何界面框架。
pub trait LanEventSink: Send + Sync + 'static {
    fn emit(&self, event: &str, payload: &serde_json::Value);
}

/// 不上报任何事件的事件出口（测试与不需要界面通知的宿主使用）。
pub struct NoopEventSink;

impl LanEventSink for NoopEventSink {
    fn emit(&self, _event: &str, _payload: &serde_json::Value) {}
}

/// 事件名，与旧 Tauri 版 `ipaste://` 事件名保持一致。
pub mod events {
    pub const EVENT_DEVICE_LIST_CHANGED: &str = "ipaste://device-list-changed";
    pub const EVENT_DEVICE_STATUS_CHANGED: &str = "ipaste://device-status-changed";
    pub const EVENT_PAIR_REQUEST: &str = "ipaste://pair-request";
    pub const EVENT_PAIR_RESOLVED: &str = "ipaste://pair-resolved";
    pub const EVENT_PAIR_INVITE_STATE: &str = "ipaste://pair-invite-state";
    pub const EVENT_PAIR_JOIN_FAILED: &str = "ipaste://pair-join-failed";
    pub const EVENT_NEARBY_DEVICES: &str = "ipaste://nearby-devices";
    pub const EVENT_DEVICE_CLIP_RECEIVED: &str = "ipaste://device-clip-received";
    pub const EVENT_DEVICE_CONTENT_CHANGED: &str = "ipaste://device-content-changed";
    pub const EVENT_DEVICE_CLIP_RECEIVE_FAILED: &str = "ipaste://device-clip-receive-failed";
    pub const EVENT_DEVICE_CATEGORY_SENT: &str = "ipaste://device-category-sent";
    pub const EVENT_DEVICE_CATEGORY_RECEIVED: &str = "ipaste://device-category-received";
}

/// 已解码的 RGBA 位图（宽、高、像素数据），可直接写入系统剪贴板。
pub struct RgbaImage {
    pub width: usize,
    pub height: usize,
    pub bytes: Vec<u8>,
}

/// 把收到的内容写入系统剪贴板的能力。由宿主应用实现，传输层不依赖具体平台。
///
/// 返回值用于回环抑制：写入后本机的剪贴板监听不应再把这段内容当作新复制的内容推送回去。
pub trait LanClipboard: Send + Sync + 'static {
    /// 读取当前剪贴板，返回 (clip_type, 内容)。图片内容为 PNG 字节；剪贴板为空时返回 None。
    /// 仅用于回应已配对设备的「索取当前剪贴板」请求。
    fn read_current(&self) -> Result<Option<(String, ClipboardContent)>, String>;
    fn write_text(&self, text: &str) -> Result<(), String>;
    /// 把已入库的图片写入系统剪贴板。`png_path` 是该图片落盘后的文件路径。
    fn write_image(&self, png_path: &str) -> Result<(), String>;
}

/// 剪贴板内容：文本原文，或图片的 PNG 字节。
pub enum ClipboardContent {
    Text(String),
    Png(Vec<u8>),
}

/// 不写入任何内容：只入库、不动系统剪贴板（测试与无剪贴板的宿主使用）。
#[cfg(test)]
pub struct NoopClipboard;

#[cfg(test)]
impl LanClipboard for NoopClipboard {
    fn read_current(&self) -> Result<Option<(String, ClipboardContent)>, String> {
        Ok(None)
    }

    fn write_text(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn write_image(&self, _png_path: &str) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ClipSource {
    Current,
    Item {
        id: String,
    },
    /// 分组（category）条目：id 为 `category_items.id`，category_id 为其所属分组。
    CategoryItem {
        id: String,
        #[serde(rename = "categoryId")]
        category_id: String,
    },
}

/// session loop 的控制指令。发送/断开类由 DeviceLinkRegistry 分发，
/// 会话循环（session）消费。
#[derive(Debug)]
pub enum ControlMsg {
    /// One job owns the outgoing stream until the category batch is complete.
    SendCategory {
        category_name: String,
        category_color: String,
        items: std::sync::Arc<[ipaste_core::model::CategoryItem]>,
        written: tokio::sync::oneshot::Sender<Vec<bool>>,
    },
    SendClip {
        clip_type: String,
        payload: Vec<u8>,
        /// 分组名（按名称在接收端匹配/创建分组）；None = 历史/无分组。
        category_name: Option<String>,
        /// 分组颜色（随分组名一起传，新建分组时采用）。
        category_color: Option<String>,
        /// 条目的重命名显示名；None = 未重命名。
        display_name: Option<String>,
        /// true = 捕获即自动同步（接收端静默入库）。
        auto: bool,
        /// 发起方 EndpointId hex（回环抑制）；手动发送无 origin。
        origin_node_id: Option<String>,
    },
    RequestClip,
}

/// 本机设备名（host 名兜底 iPaste-device）。
pub fn device_name() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_else(|| "iPaste-device".to_string())
}

// ---- 事件 payload（与旧 Tauri 版 events.rs 中的同步相关结构逐字段一致）----

use ipaste_core::model::{DeviceInfo, DeviceOnline};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceListChanged {
    pub devices: Vec<DeviceInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStatusChanged {
    pub node_id: String,
    pub status: DeviceOnline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairRequested {
    pub request_id: String,
    pub device_name: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairResolved {
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairInviteState {
    pub ticket: Option<String>,
    /// epoch 毫秒；None = 无有效邀请。
    pub expires_at: Option<u64>,
    /// 6 位 PIN（同局域网短码配对用）；None = 无有效邀请。票据秘密永不透出。
    pub pin: Option<String>,
    /// 本机指纹（endpoint_id 前 4 字节 hex，8 字符），供双端人工核对。
    pub fingerprint: Option<String>,
}

/// 附近设备表快照；只含展示字段，地址与中继留在后端。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyDevicesChanged {
    pub devices: Vec<NearbyDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairJoinFailed {
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceClipReceived {
    pub node_id: String,
    pub clip_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceClipReceiveFailed {
    pub node_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCategorySent {
    pub node_id: String,
    pub category_name: String,
    pub sent: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCategoryReceived {
    pub node_id: String,
    pub category_name: String,
    pub count: u32,
    pub failed: u32,
}

/// 附近设备的展示信息：只有名字与端点 ID，不含地址。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyDevice {
    pub device_name: String,
    pub endpoint_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_source_deserializes_all_variants() {
        assert!(matches!(
            serde_json::from_str::<ClipSource>(r#"{"kind":"current"}"#).unwrap(),
            ClipSource::Current
        ));
        assert!(matches!(
            serde_json::from_str::<ClipSource>(r#"{"kind":"item","id":"abc"}"#).unwrap(),
            ClipSource::Item { .. }
        ));
        match serde_json::from_str::<ClipSource>(
            r#"{"kind":"categoryItem","id":"i1","categoryId":"c1"}"#,
        )
        .unwrap()
        {
            ClipSource::CategoryItem { id, category_id } => {
                assert_eq!(id, "i1");
                assert_eq!(category_id, "c1");
            }
            _ => panic!("wrong variant"),
        }
    }
}
