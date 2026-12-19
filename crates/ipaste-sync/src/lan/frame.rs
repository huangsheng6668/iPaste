//! 长度前缀 JSON 帧编解码（4 字节大端长度 + UTF-8 JSON，严格限制 MAX_FRAME_BYTES）。

use thiserror::Error;

use crate::lan::protocol::{SyncFrame, MAX_FRAME_BYTES};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FrameError {
    #[error("同步帧体积超限：{actual} > {limit} 字节")]
    FrameTooLarge { actual: usize, limit: usize },
    #[error("同步帧长度不足或截断")]
    UnexpectedEof,
    #[error("同步帧 JSON 解析失败：{0}")]
    InvalidJson(String),
}

pub fn encode_frame(frame: &SyncFrame) -> Result<Vec<u8>, FrameError> {
    let payload = serde_json::to_vec(frame).map_err(|e| FrameError::InvalidJson(e.to_string()))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(FrameError::FrameTooLarge {
            actual: payload.len(),
            limit: MAX_FRAME_BYTES,
        });
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_frame_slice(bytes: &[u8]) -> Result<SyncFrame, FrameError> {
    if bytes.len() < 4 {
        return Err(FrameError::UnexpectedEof);
    }
    let len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::FrameTooLarge {
            actual: len,
            limit: MAX_FRAME_BYTES,
        });
    }
    if bytes.len() < 4 + len {
        return Err(FrameError::UnexpectedEof);
    }
    serde_json::from_slice(&bytes[4..4 + len]).map_err(|e| FrameError::InvalidJson(e.to_string()))
}
