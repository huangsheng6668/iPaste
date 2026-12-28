# iPaste 原生 GPUI 迁移安全、依赖与数据交接审计报告

> 这是退役前的审计快照，表中路径和发布决策对应当时的源码。当前工作区已移除旧桌面工程，保留升级兼容。最新发布策略和未完成的三端验收见[退役记录](gpui-1.0-rollout-and-retirement.md)。
>
> 日期：2026-12-20 · 分支：`gpui-migration`（基线对照 `main` @ `4919dc5` / v1.12.1）
>
> **Gate 3 状态**：本机（Windows x64）可离线完成的架构、安全、密码学验签、故障恢复、隐私 Canary 审计与通道隔离验证已全部通过；**macOS Intel (`x86_64-apple-darwin`)、macOS Apple Silicon (`aarch64-apple-darwin`) 真机构建/公证、三平台签名安装实测及端到端 A/B/C 性能对比仍为 PENDING**，须在正式切流或移除 Vue/Tauri 前由真机补齐并获显式批准。

---

## 1. 三目标候选产物与系统门槛矩阵

| 目标三元组 | 最低系统要求 | 运行时渲染 / 文本栈 | Release 产物审计状态 | 签名 / 公证 |
|---|---|---|---|---|
| `x86_64-pc-windows-msvc` | Windows 10 1703 (Build 15063)+（`IDWriteFactory5`、`icuuc.dll`、D3D11 FL10.1） | GPUI `=0.2.2`（Direct3D 11 + DirectComposition + DirectWrite + IMM32） | **已本地 Release 编译并静态审计（v1.14.0）**：`target/release/ipaste-gpui.exe`，大小 `16,672,256` bytes（15.90 MiB），SHA-256 `e28cb3e3132823d2946ea58fe0a28a943a78fd9b8c9e95bb5ca51c6b07713d64`，`FORBIDDEN_DEPS=NONE` | CI `v1.14.0` 使用 `TAURI_SIGNING_PRIVATE_KEY` 签发 `version:1.14.0`（NSIS `iPaste_1.14.0_x64-setup.exe`） |
| `aarch64-apple-darwin` | macOS 10.15.7+（Metal） | GPUI `=0.2.2`（Metal + CoreText/`font-kit`） | **由 CI `v1.14.0` (`macos-15-intel` 交叉编译) 产出并校验 `FORBIDDEN_DEPS=NONE`** | CI `TAURI_SIGNING_PRIVATE_KEY` 签名 + 自签名/ad-hoc codesign（Apple 公证 PENDING） |
| `x86_64-apple-darwin` | macOS 10.15.7+（Metal） | GPUI `=0.2.2`（Metal + CoreText/`font-kit`） | **由 CI `v1.14.0` (`macos-15-intel`) 产出并校验 `FORBIDDEN_DEPS=NONE`** | CI `TAURI_SIGNING_PRIVATE_KEY` 签名 + 自签名/ad-hoc codesign（Apple 公证 PENDING） |

> 独立 OCR Sidecar：`mocr_engine` 维持独立进程隔离（Windows x64 / macOS arm64），`ipaste-gpui` 主进程绝不链接 `ort` / `ort-sys` / `onnxruntime`。

### 1.1 Windows x64 Release 依赖与 PE 导入表审计

- 依赖树校验（`cargo tree --locked -p ipaste-gpui -e normal`）：
  - 禁用运行时命中：**NONE**（零 `tauri`、零 `wry`、零 `webview2-com`、零 `ort`、零 `ort-sys`、零 `blade-graphics`、零 `wayland-client`）。
  - 守护测试：`apps/ipaste-gpui/tests/workspace_metadata.rs`（CI 常驻）。
- PE 导入表（`llvm-objdump -p target/release/ipaste-gpui.exe`）：
  - 仅包含 Windows 系统原生 DLL 与 UCRT：`advapi32.dll`、`bcryptprimitives.dll`、`comctl32.dll`、`d3d11.dll`、`dcomp.dll`、`dwmapi.dll`、`dwrite.dll`、`dxgi.dll`、`gdi32.dll`、`icuuc.dll`、`imm32.dll`、`kernel32.dll`、`ntdll.dll`、`ole32.dll`、`oleaut32.dll`、`shell32.dll`、`user32.dll`、`VCRUNTIME140.dll` 及 `api-ms-win-core-synch/winrt/crt/shcore` API-set。
  - 确认无 `WebView2Loader.dll`、无 `onnxruntime.dll`、无嵌入式 JS 引擎。

---

## 2. 安全检查清单（Task 4）

| 检查项 | 验证证据 / 位置 | 状态 |
|---|---|---|
| 原生产物无 Tauri / Wry / WebView / JS / Action Executor | `workspace_metadata.rs` + `cargo tree` + PE 导入表 + 源码正则扫描 `apps/ipaste-gpui/src` 零命中 | **PASS（Win x64）** / macOS PENDING |
| 视图/窗口层零直接 SQL 与 `rusqlite` 调用 | 扫描 `apps/ipaste-gpui/src/{views,windows}` 零 `rusqlite`/`SELECT`/`INSERT`/`UPDATE`/`DELETE`/`CREATE TABLE` | **PASS** |
| 遗留 `automations` / `automation_runs` 零触碰 | `crates/ipaste-core/src/store.rs` 与 `src-tauri/src/store.rs` SQLite authorizer 断言零语句命中 + 原始行字节比对一致；`migration_bridge_drills.rs` 复验 | **PASS** |
| 图片根目录边界、防路径穿越/符号链接/超大图炸弹 | `crates/ipaste-ocr/src/dispatch.rs` + `crates/ipaste-core/src/store.rs` 路径校验与大小上限测试 | **PASS** |
| 设置脱敏与凭据隔离 | `Store::settings()` 返回脱敏字段（空明文 API Key + `has_api_key`）；`DeviceIdentity` / `CloudSyncService` / `OpenAiOcr` 均走 `CredentialStore` 抽象，不向 UI 状态泄漏明文 | **PASS** |
| 凭据库不可用时 fail closed 且不覆盖旧身份 | `migration_bridge_drills.rs::handoff_failure_drills_abort_safely_and_keep_prior_data_intact`（Drill 6） | **PASS** |
| 云同步数据流白名单（绝不上传自动历史/图片/非白名单字段） | `crates/ipaste-sync/tests/cloud_allowlist.rs` + `crates/ipaste-core/src/sync_policy.rs` | **PASS** |
| LAN v6 已撤销设备与关闭自动推送的 fail-closed 拦截 | `crates/ipaste-sync/tests/{lan_loopback,v6_compat}.rs`（撤销设备在任何写副作用前静默拒绝；图片/关闭策略绝不自动推送；配对速率限制与 120s 票据 TTL） | **PASS** |
| 更新器防篡改 / 防错目标 / 防降级 / 防未授权跳转 / 无 shell 安装器 | `crates/ipaste-updater/tests/{verifier_security,upgrade_flow}.rs`（`minisign-verify = "=0.3.0"` 密码学验签、私有构造 `VerifiedArtifact`、严格 `version:` + target/product 绑定、`redirect::Policy::none()`、HTTPS 约束、分阶段原子替换与健康失败自动回滚；`crates/ipaste-updater/src` 零 `Command::new`） | **PASS** |
| Legacy Tauri 与 Native GPUI 发布通道物理隔离 | `scripts/lib/release-channels.mjs` + `scripts/release-channels.node-test.mjs`（6/6 PASS：独立 manifest/tag/prefix、缺任一目标拒绝 finalize、保留 `Tauri CLI >= 2.11.5` `version:` 校验） | **PASS** |
| Canary 合成秘密零泄漏审计 | `apps/ipaste-gpui/tests/migration_bridge_drills.rs::canary_privacy_audit_has_zero_leaks_across_settings_receipts_and_errors`（校验设置 JSON、设备身份 Debug、云同步视图 Debug、安装回执 Debug 中零出现 Cloud/OCR/Device/Clipboard Canary 串） | **PASS** |
| macOS 辅助功能（Accessibility）与录屏（Screen Recording）实机权限弹窗 | `crates/ipaste-platform/src/permissions.rs` 与 `capture_geometry.rs` 已覆盖策略状态机，实机弹窗待 macOS 主机验证 | **PENDING（macOS 主机）** |

---

## 3. 一次性用户数据交接、向后安全与故障恢复演练（Task 6）

全部演练均在临时目录与 `InMemoryCredentialStore` 上运行（见 `apps/ipaste-gpui/tests/migration_bridge_drills.rs`），未触碰宿主机 `%APPDATA%\com.ipaste.desktop`、系统凭据管理器或网络：

1. **v1.12.1 一次性夹具交接与向后桥安全**（`disposable_v1_12_1_fixture_handoff_and_backward_bridge_safety`）：
   - 构造含历史文本/图片、分类快照、Canary 凭据替身、设备身份及 `automations`/`automation_runs` 遗留表的 v1.12.1 夹具。
   - 在 `MigrationLease` 下执行一致性 `SQLite Backup` + 引用图片校验备份，移交租约给原生 GPUI 启动并确认租约自动释放。
   - 原生 GPUI 完整承接数据并写入更新后，由无动作过渡桥重新打开同一库：确认新数据可读、设备身份一致、遗留动作表原始行完好无损。
2. **故障阻断与恢复演练**（`handoff_failure_drills_abort_safely_and_keep_prior_data_intact`）：
   - 旧进程仍在运行 → 报 `legacy_process_running` 阻断，不打开库、不释放租约；
   - `MigrationLease` 冲突 → 报 `migration_lease_busy` 拒绝并发迁移；
   - `SingleInstanceLock` 冲突 → 报 `instance_lock_busy` 阻止双开；
   - 引用图片缺失 → 一致性备份中止报错；
   - `DataProfile::Preview` 隔离 → 永久锁定在独立目录，绝不触碰生产数据根；
   - 凭据库锁定/报错 → 主设置安全降级不泄密，身份与云同步 fail closed 且恢复后旧凭据完好；
   - 数据库文件头损坏 → `Store::open` 16 字节 SQLite 魔数头 fail-closed 保留现场，可通过已验证备份完整恢复到新目录启动。

---

## 4. 切流过渡与用户告知草案（仅供审批，未发布）

- **过渡窗口原则**：在现有 Tauri 用户完成升级至无动作过渡桥之前，保留旧版 `latest.json` 通道与既有 minisign 公钥不变；原生 GPUI 先发布到独立 `native-preview` / `native-latest` 通道，绝不向旧 Tauri 客户端推送不兼容元数据。
- **最低系统变更说明（拟入正式发布说明与七语 README）**：
  - Windows x64：要求 Windows 10 1703 (Build 15063) 及以上且支持 Direct3D 11（Feature Level 10.1+），不再依赖 WebView2 Runtime。
  - macOS Apple Silicon / Intel：要求 macOS 10.15.7 及以上且支持 Metal。
- **备份与回退指引**：交接前自动创建经只读 `integrity_check` 验证的 SQLite 与引用图片备份；如遇异常需回退，**不执行降级覆盖**，改为安装更高版本号的已签名维护版（无动作过渡桥或修复版原生包），原有数据库与分类快照保持向前/向后兼容。
- **离线环境**：无网络时所有本地剪贴板历史、搜索、分类、本地 OCR（Windows Paddle / macOS Vision / 本地 `mocr_engine`）照常可用；手动更新包仍强制校验本地 minisign 签名与目标三元组。
