# iPaste 代理指南

## 产品方向

iPaste 是一款本地优先的 macOS 和 Windows 托盘剪贴板管理器。当前应用采用类似 Paste 的工作流：后台捕获剪贴板、以键盘为主的浮动历史面板、快速搜索、用于保存片段的分类，以及把选中的片段直接粘贴回之前聚焦的应用。

## 当前能力

- 将 macOS 和 Windows 作为一等桌面目标平台支持。
- 以托盘应用形式运行，提供主面板（默认 `Command/Ctrl + Shift + V`）与截图 OCR（默认 `Command/Ctrl + Shift + O`）的可自定义全局快捷键。
- 自动捕获文本与图片剪贴板历史（SQLite 本地存储，按内容哈希去重）。
- 分类：创建、重命名、改色、排序，手动把历史片段存为快照。
- 搜索历史与分类片段；键盘为主的选择与回贴流程。
- 图片查看器与截图 OCR：支持图片预览、缩放、旋转、复制回剪贴板，以及 OCR 文本提取；提供全局快捷键（默认 `Command/Ctrl + Shift + O`）全屏遮罩选区截图，冻结多屏帧裁剪后自动识别并复制文本到剪贴板，弹出独立 OCR 结果窗口；OCR 结果窗与图片查看器均支持在本地引擎与 OpenAI 兼容云端端点间实时切换重跑。
- 多 OCR 引擎支持：本地引擎（macOS 走系统 Vision、Windows 走 PaddleOCR 模型快速/精确模式）；日语·漫画专用 Manga-OCR（通过 `mocr_engine` 独立 ONNX 推理 sidecar 进程本地运行，Windows x64 / macOS Apple Silicon 原生无 Python 依赖，设置中提供模型下载，异常时安全回退至系统 OCR 或 Python 服务）；通用 OpenAI 兼容接口（支持保存多个 Base URL/模型/Key 配置并指定主接口，429 限流时按列表顺序自动切换备用接口；可自定义共用 System/User Prompt 消息列表与 `{recognition_language}` 语言占位符，各接口 API Key 分别安全存于系统凭据管理器）。
- 追加复制：临时合并多段文本复制。
- 跨设备同步（lan_sync v5）：iroh 1.0（QUIC，n0 中继默认/可自托管）跨网直连；票据一次性邀请配对；同局域网短码配对（host 显示 6 位 PIN + 每 2s UDP 42691 广播邀请快照，guest 常驻监听维护 8s TTL 附近设备表，凭 PIN 走 PairRequest 复用既有拨号/确认/落库/会话流程；跨网络完整票据路径保持不变）；paired_devices 信任表（撤销=静默拒绝）；多设备并发 DeviceLink + 断线退避重连；应用层帧明文（传输加密由 QUIC TLS 承担）。心跳死亡检测委托给 QUIC（conn.closed 监视任务），不做应用层漏 Pong 计数——对 spec §5 的既定偏差。剪贴板捕获即自动推送（文本/链接/颜色/HTML 自动，图片/文件手动，按设备三态偏好，含全局开关与回环抑制；追加复制合并期间不自动推送）。
- 云同步：自托管 API 地址 + 密钥，仅同步分类与保存的文本类条目。
- 快捷动作：保存 shell 命令为面板动作（可确认、输出流式展示、JSON 导入导出）。
- 多语言界面与签名自动更新（GitHub Releases / Cloudflare R2）。

账户认证、附件/富媒体云同步、高级来源应用识别等仍未做，按产品优先级推进。

## 技术栈

- 使用 Tauri v2 构建桌面外壳和原生系统集成。
- 使用 Vue 3，并采用 `<script setup lang="ts">`。
- 通过 Vite 插件使用 Tailwind CSS v4。
- 使用 Pinia 管理共享界面和数据状态。
- 使用 lucide-vue-next 提供图标。不要把表情符号当作界面图标。
- 使用 Rust 命令实现持久化存储、托盘行为、全局快捷键、剪贴板轮询和粘贴自动化。

## 界面系统

权威设计参考从 `design-system/ipaste/MASTER.md` 开始，该文档由 `ui-ux-pro-max` 生成；以下桌面应用适配规则优先级更高。

- 产品气质：安静、快速、聚焦，具备工具软件应有的可靠感。
- 布局：紧凑的应用外壳、键盘优先的搜索、密集且易扫描的片段卡片。
- 配色：以中性应用表面为主，使用青绿色表示焦点和操作状态；橙色只用于破坏性操作或高强调动作。
- 字体：默认使用系统界面字体栈，以获得原生桌面体验；标题保持紧凑。
- 圆角：卡片和控件最大 8px，除非平台浮窗表面需要更柔和的圆角。
- 动效：过渡时长保持在 150 到 200 毫秒；尊重减少动态效果设置。
- 可访问性：每个可交互元素都需要清晰的焦点状态和可预测的 Tab 顺序。
- 不要在应用外壳中加入营销式首屏。
- 不要使用装饰性渐变光斑、嵌套卡片，或会造成布局跳动的悬停变换。

## 架构规则

- 原生专属行为保留在 Rust 中，并通过小而清晰的 Tauri 命令暴露。
- Vue 组件尽量保持展示职责；共享数据放在 Pinia store 中。
- 自动剪贴板历史和用户保存到分类的条目是两个不同的产品概念。
- 不同步自动历史。未来只有用户保存的分类内容可以进入同步范围。
- 分类条目以快照形式持久化，确保它们不会因为历史清理而丢失。
- 按内容哈希对捕获到的文本去重。
- 避免没有明确迁移路径的破坏性文件或数据库迁移。

## Rust 模块布局

`src-tauri/src/` 按领域拆分为独立模块：

- `lib.rs`：Tauri 构建入口（`run()` 组合根）与跨模块共享常量。新增代码按模块归属，不要往 lib.rs 堆；lib.rs 不做 glob 再导出，其他模块一律用显式路径（如 `crate::util::now`）引用。
- `models.rs`：命令和模块共享的结构化 serde 数据模型（含 ts-rs TS 导出注解）。
- `error.rs`：`AppError` 统一错误契约（code/message/params），全部 Tauri 命令返回 `Result<T, AppError>`；新增错误先加变体与 code。
- `events.rs`：前后端事件契约唯一来源（事件名常量 + payload 结构体 + events.ts 生成测试）；Rust 侧其他文件不得出现 `ipaste://` 字面量。
- `util.rs`：跨模块共享的纯函数辅助（哈希/剪贴板类型检测/预览、`clean_*` 入参校验清理、`now`、本地化文案）。
- `store.rs` + `store/`：SQLite 持久化。子模块按域拆分（clips/categories/settings/automations/sync/devices/migrations/secrets/rows/test_support，devices 为 lan_sync paired_devices 信任表），统一 `xxx_with_conn` 事务模式。
- `capture/`：截图与选区 OCR——`mod.rs` 会话编排与冻结帧管理（24 位无压缩 BMP 聚合缓冲写入）、`screen.rs` 多显示器整屏抓取、`overlay.rs` 全屏遮罩窗口生命周期、`selection.rs` 选区几何计算与多屏坐标转换。
- `clipboard.rs`：剪贴板捕获、规范化和写回。
- `cloud.rs`：自托管同步 API 客户端（store 侧调用 cloud，cloud 不依赖 store）。
- `ocr/`：图片与截图 OCR——`mod.rs` 状态检测与调度、`installer.rs` Windows Paddle 资源安装器、`paddle.rs` Windows Paddle 识别管线、`openai.rs` OpenAI 兼容端点（base64 inline + chat/completions，支持自定义多角色 Prompt 列表与 `{recognition_language}` 语言占位符动态插值）、`tokens.rs` macOS/Windows 共享行内分词、`vision.rs` macOS Vision 管线、`mocr.rs` Manga-OCR 调度与 Python 服务桥接、`mocr_onnx.rs` 本地 ONNX 推理桥接、`mocr_installer.rs` Manga-OCR 模型下载器。
- `bin/mocr_engine.rs`：Manga-OCR 独立 ONNX 推理 sidecar 进程（进程隔离解耦 onnxruntime / mnn CRT 冲突，Windows x64 与 macOS Apple Silicon aarch64，通过行式 JSON 与主进程通信）。
- `window.rs`：主面板/设置/放大预览/设备管理/OCR 结果/OCR 遮罩窗口、原生面板行为和窗口定位（辅助窗口统一走 `show_auxiliary_window`，OCR 遮罩走专用无边框全屏展示）。
- `tray.rs`：系统托盘、菜单文案与菜单事件处理。
- `shortcut.rs`：全局快捷键注册与更新（面板唤出与截图 OCR）。
- `paste.rs`：目标应用激活与触发粘贴（含粘贴编排与快捷键投递）。
- `automation.rs`：自动化动作的进程执行与事件流。
- `commands.rs`：向 UI 暴露模块函数的薄 Tauri 命令层（业务编排在域模块中）。
- `lan_sync/`：跨设备同步（protocol/frame/ticket/discovery/session/registry/identity/commands/pair_guard 分层，v5 协议见各文件头注释）。

原生 GPUI 版（`apps/ipaste-gpui`）的设备同步在 `crates/ipaste-sync/src/lan/`，与上面的旧版传输层同源且线上互通；两份代码需保持线格式与设备身份一致。原生版的接线在 `apps/ipaste-gpui/src/sync.rs`，不含旧版的主动发送（右键“发送到设备”）。

新增后端功能时：数据模型进 `models.rs`，持久化进 `store/`，平台能力进对应域模块，命令层保持薄壳。跨平台代码用 `#[cfg(target_os = "...")]` 包裹，并保持逐平台 import 与代码块一致。

## Rust 规范

- 对命令载荷使用带 `serde` 的结构化数据模型。
- 修改 `models.rs` 共享模型或 `events.rs` 事件契约后，运行 `npm run gen:types` 并把 `src/types/generated/` 的再生成结果一并提交（CI 校验新鲜度）。
- 将 SQLite 访问封装在小型存储层后面。
- Tauri 命令统一返回 `Result<T, AppError>`（`error.rs`，序列化为 `{code, message, params}`）；前端按 code 分支，不解析 message。
- 避免让面向界面的命令执行长时间阻塞操作。
- 平台特定的输入模拟应统一放在一个辅助函数后面。
- 在 macOS 上，需要说明直接粘贴依赖辅助功能权限。

## Vue 规范

- 使用组合式接口和 `<script setup lang="ts">`。
- 组件类型应使用本地 `types.ts` 模型。
- 优先使用计算状态，避免重复保存派生状态。
- 面板内的键盘快捷键应通过明确行为体现可发现性，不要使用大段说明文案。
- 命令按钮以及分类、类型提示应使用 lucide 图标。

## 前端结构

- `stores/ipasteStore.ts`：数据快照缓存与 CRUD 包装；`stores/lib/` 为纯函数库（ordering/selection/settings 清洗/automationFilter/automationTransfer，均带单测）；`stores/uiStore.ts` 为 toast 等瞬态 UI 状态。
- `composables/`：按功能簇拆分——useAppEvents（全局事件接线）、useQuickPreview、useAutomationFlow、useClipContextMenu、usePanelKeyboard、useClipListScroll、useDragSort（两处排序共用的指针拖拽引擎）、useDeviceSync、useUpdater、useShortcutRecorder（主面板与 OCR 快捷键录制）、useOcrEngineSelect（OCR 结果与查看器引擎动态切换）、useOpenaiOcr（OpenAI 端点配置、自定义 Prompt 消息增删/重置与测试）、useOcrInstaller / useMocrInstaller（Paddle / Manga 模型下载状态管理）、useRegionSelection（截图框选计算）等。
- App.vue 保留多窗口路由、面板布局骨架、composable 接线，以及少量面板级残留（条目内联重命名、分类 CRUD 包装、更新检查节流）；新增交互逻辑先进 composable，展示组件保持无业务状态。
- 错误双通道：加载失败走 store.error 持久横幅；动作失败走 uiStore.pushToast（ErrorToast.vue 渲染）。
- `lib/env.ts` 是 isTauri 唯一来源；事件名一律用 `types/generated/events` 的 IPASTE_EVENTS。

## 验证

在声明重要功能完成前，按涉及面运行：

- 前端改动：`npm run lint`、`npm test`（Vitest 单测）、`npm run build`。
- Rust 改动：`cargo check --manifest-path src-tauri/Cargo.toml`、`cargo test --manifest-path src-tauri/Cargo.toml`。
- 改动共享模型/事件契约：另跑 `npm run gen:types` 并确认 `git diff --exit-code -- src/types/generated` 干净。
- macOS 专属 cfg 分支在 Windows 上无法编译验证，推送后以 CI macos-15 为准。

涉及界面工作时，需要检查桌面和窄视口表现，并确认文本不会重叠或溢出控件。GUI 交互路径（拖拽排序、快捷预览、右键菜单流等）自动化测试覆盖有限，重大改动合并前需人工冒烟。

## 发布流程

发布新版本时按以下顺序操作：

- 先确认当前分支和工作区状态：`git status --short --branch`。
- 运行 `npm run release`，根据提示输入新版本号。例如当前版本是 `0.9.9` 时，发布输入 `0.10.0`。
- 脚本会同步更新 `package.json`、`package-lock.json`、`src-tauri/tauri.conf.json` 和 `src-tauri/Cargo.toml`；如果 `src-tauri/Cargo.lock` 因版本号变化产生改动，也一并纳入提交。
- 发版前至少运行 `npm run build`（包含 sidecar 时可运行 `npm run build:all`）。涉及 Rust 或 Tauri 原生逻辑时，再运行 `cargo check --manifest-path src-tauri/Cargo.toml`。
- 更新器开启了 `requireSignedVersion`，要求 `@tauri-apps/cli` >= 2.11.5（该版本起 `tauri build` 才会把版本写进签名的 trusted comment）。CLI 更老时签出的包能正常发布，但所有已安装用户点「检查更新」都会报「更新包校验失败」。发布工作流用 `scripts/verify-updater-signatures.mjs` 兜底校验，不要降级 CLI。
- 暂存并提交本次发布相关改动：`git add -A`，然后 `git commit -m "chore: release v版本号"`，例如 `git commit -m "chore: release v0.10.0"`。
- 创建发布标签：`git tag v版本号`，例如 `git tag v0.10.0`。
- 推送主分支和标签：`git push origin main`，然后 `git push origin v版本号`。
- 发布工作流把 release 建成草稿：矩阵 job 只上传产物，`finalize` job 收齐并校验全部平台的 `.sig`（必须带 `version:`）后才生成 `latest.json`、把草稿转正并置为 latest。任一平台失败时 release 停在草稿，用户不会拿到缺平台的更新清单。
- 某个平台 job 因 runner 网络抖动失败（如 `Connect Timeout Error`）时，在该次 run 上重跑失败 job；产物补齐后在 Actions 手动运行 `Finalize release`（输入 `iPaste-v版本号`）重建清单即可，无需重建其他平台。
- 远端发布工作流由 `v*` 标签触发。推送标签后，需要检查 GitHub Actions 运行结果和发布产物。
