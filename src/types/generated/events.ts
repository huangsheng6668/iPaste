// AUTO-GENERATED from src-tauri/src/events.rs — do not edit.
// Run `npm run gen:types` to regenerate.
// clipUpdated 由前端发起（useClipEditor），其余由 Rust 发起。
export const IPASTE_EVENTS = {
  clipboardCaptured: "ipaste://clipboard-captured",
  captureError: "ipaste://capture-error",
  listeningChanged: "ipaste://listening-changed",
  appendCopyChanged: "ipaste://append-copy-changed",
  settingsChanged: "ipaste://settings-changed",
  panelVisibilityChanged: "ipaste://panel-visibility-changed",
  shortcutOpened: "ipaste://shortcut-opened",
  ocrScreenshotError: "ipaste://ocr-screenshot-error",
  ocrOverlaySessionStart: "ipaste://ocr-overlay-session-start",
  ocrInstallProgress: "ipaste://ocr-install-progress",
  mocrInstallProgress: "ipaste://mocr-install-progress",
  automationRunStarted: "ipaste://automation-run-started",
  automationRunOutput: "ipaste://automation-run-output",
  automationRunFinished: "ipaste://automation-run-finished",
  deviceListChanged: "ipaste://device-list-changed",
  deviceStatusChanged: "ipaste://device-status-changed",
  pairRequest: "ipaste://pair-request",
  pairResolved: "ipaste://pair-resolved",
  pairInviteState: "ipaste://pair-invite-state",
  pairJoinFailed: "ipaste://pair-join-failed",
  nearbyDevices: "ipaste://nearby-devices",
  deviceClipReceived: "ipaste://device-clip-received",
  deviceContentChanged: "ipaste://device-content-changed",
  deviceClipReceiveFailed: "ipaste://device-clip-receive-failed",
  deviceCategorySent: "ipaste://device-category-sent",
  deviceCategoryReceived: "ipaste://device-category-received",
  clipUpdated: "ipaste://clip-updated",
  clipQrDetected: "ipaste://clip-qr-detected",
} as const;

export type IpasteEventName = (typeof IPASTE_EVENTS)[keyof typeof IPASTE_EVENTS];
