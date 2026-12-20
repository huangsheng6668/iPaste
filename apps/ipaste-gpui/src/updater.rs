//! 原生 GPUI 更新弹窗状态机：
//! - 全部网络/验签/安装工作运行在 GPUI 事件循环之外；
//! - 关闭/隐藏/重新打开窗口绝不重复触发下载或安装；
//! - 仅展示安全错误码，绝不显示或记录任何凭据与用户数据。

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateDialogPhase {
    #[default]
    Idle,
    Checking,
    Available {
        version: String,
        notes: Option<String>,
    },
    Downloading {
        version: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Verifying {
        version: String,
    },
    Installing {
        version: String,
    },
    RestartPending {
        version: String,
    },
    Failed {
        safe_code: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateDialogState {
    pub visible: bool,
    pub phase: UpdateDialogPhase,
    pub generation: u64,
    pub install_in_flight: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDialogEvent {
    Open,
    CloseOrHide,
    StartCheck,
    UpdateAvailable {
        version: String,
        notes: Option<String>,
    },
    RequestInstall,
    DownloadProgress {
        generation: u64,
        version: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    BeginVerifying {
        generation: u64,
        version: String,
    },
    BeginInstalling {
        generation: u64,
        version: String,
    },
    RestartRequired {
        generation: u64,
        version: String,
    },
    Failed {
        generation: u64,
        safe_code: String,
    },
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDialogEffect {
    CheckForUpdates { generation: u64 },
    StartDownloadAndInstall { generation: u64, version: String },
    CancelActive { generation: u64 },
}

pub fn reduce_update_dialog(
    state: &mut UpdateDialogState,
    event: UpdateDialogEvent,
) -> Vec<UpdateDialogEffect> {
    let mut effects = Vec::new();
    match event {
        UpdateDialogEvent::Open => {
            state.visible = true;
        }
        UpdateDialogEvent::CloseOrHide => {
            // 关闭/隐藏弹窗不中止已启动的后台更新，也不清空 in_flight 守卫
            state.visible = false;
        }
        UpdateDialogEvent::StartCheck => {
            if state.install_in_flight {
                return effects;
            }
            state.generation = state.generation.saturating_add(1);
            state.phase = UpdateDialogPhase::Checking;
            effects.push(UpdateDialogEffect::CheckForUpdates {
                generation: state.generation,
            });
        }
        UpdateDialogEvent::UpdateAvailable { version, notes } => {
            if state.install_in_flight {
                return effects;
            }
            state.phase = UpdateDialogPhase::Available { version, notes };
        }
        UpdateDialogEvent::RequestInstall => {
            if state.install_in_flight {
                return effects;
            }
            let version = match &state.phase {
                UpdateDialogPhase::Available { version, .. } => version.clone(),
                _ => return effects,
            };
            state.generation = state.generation.saturating_add(1);
            state.install_in_flight = true;
            state.phase = UpdateDialogPhase::Downloading {
                version: version.clone(),
                downloaded_bytes: 0,
                total_bytes: None,
            };
            effects.push(UpdateDialogEffect::StartDownloadAndInstall {
                generation: state.generation,
                version,
            });
        }
        UpdateDialogEvent::DownloadProgress {
            generation,
            version,
            downloaded_bytes,
            total_bytes,
        } => {
            if generation != state.generation || !state.install_in_flight {
                return effects;
            }
            state.phase = UpdateDialogPhase::Downloading {
                version,
                downloaded_bytes,
                total_bytes,
            };
        }
        UpdateDialogEvent::BeginVerifying {
            generation,
            version,
        } => {
            if generation != state.generation || !state.install_in_flight {
                return effects;
            }
            state.phase = UpdateDialogPhase::Verifying { version };
        }
        UpdateDialogEvent::BeginInstalling {
            generation,
            version,
        } => {
            if generation != state.generation || !state.install_in_flight {
                return effects;
            }
            state.phase = UpdateDialogPhase::Installing { version };
        }
        UpdateDialogEvent::RestartRequired {
            generation,
            version,
        } => {
            if generation != state.generation {
                return effects;
            }
            state.install_in_flight = false;
            state.phase = UpdateDialogPhase::RestartPending { version };
        }
        UpdateDialogEvent::Failed {
            generation,
            safe_code,
        } => {
            if generation != state.generation {
                return effects;
            }
            state.install_in_flight = false;
            state.phase = UpdateDialogPhase::Failed { safe_code };
        }
        UpdateDialogEvent::Cancel => {
            if state.install_in_flight {
                effects.push(UpdateDialogEffect::CancelActive {
                    generation: state.generation,
                });
            }
            state.install_in_flight = false;
            state.generation = state.generation.saturating_add(1);
            state.phase = UpdateDialogPhase::Idle;
        }
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_reopen_never_triggers_duplicate_install() {
        let mut state = UpdateDialogState::default();
        reduce_update_dialog(&mut state, UpdateDialogEvent::Open);
        reduce_update_dialog(
            &mut state,
            UpdateDialogEvent::UpdateAvailable {
                version: "1.13.0".into(),
                notes: Some("Release notes".into()),
            },
        );
        let first = reduce_update_dialog(&mut state, UpdateDialogEvent::RequestInstall);
        assert_eq!(first.len(), 1);
        let gen = state.generation;

        // 关闭并重新打开弹窗，再次点击安装不会触发第二次后台安装
        reduce_update_dialog(&mut state, UpdateDialogEvent::CloseOrHide);
        assert!(!state.visible);
        assert!(state.install_in_flight);

        reduce_update_dialog(&mut state, UpdateDialogEvent::Open);
        let dup = reduce_update_dialog(&mut state, UpdateDialogEvent::RequestInstall);
        assert!(dup.is_empty());

        reduce_update_dialog(
            &mut state,
            UpdateDialogEvent::RestartRequired {
                generation: gen,
                version: "1.13.0".into(),
            },
        );
        assert_eq!(
            state.phase,
            UpdateDialogPhase::RestartPending {
                version: "1.13.0".into()
            }
        );
        // RestartPending 下再次点击安装也不会重复触发
        assert!(reduce_update_dialog(&mut state, UpdateDialogEvent::RequestInstall).is_empty());
    }
}
