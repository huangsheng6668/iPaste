# iPaste 代理指南

## 产品方向

iPaste 是一款本地优先的 macOS 和 Windows 托盘剪贴板管理器。当前应用采用类似 Paste 的工作流：后台捕获剪贴板、以键盘为主的浮动历史面板、快速搜索、用于保存片段的分类，以及把选中的片段直接粘贴回之前聚焦的应用。

## 当前能力

- 将 macOS 和 Windows 作为一等桌面目标平台支持。
- 以托盘应用形式运行，提供主面板（默认 `Command/Ctrl + Shift + V`）与截图 OCR（默认 `Command/Ctrl + Shift + O`）的可自定义全局快捷键。
- 自动捕获文本与图片剪贴板历史（SQLite 本地存储，按内容哈希去重）。
- 分类：创建、重命名、改色、排序，手动把历史片段存为快照。
- 搜索历史与分类片段；键盘为主的选择与回贴流程。
- 图片查看器支持预览、缩放、旋转和复制。Windows 支持截图 OCR、PaddleOCR 快速和精确模型以及 OpenAI 兼容识别。macOS 截图、Vision、Manga-OCR 调度尚未接入。
- 追加复制：临时合并多段文本复制。
- 跨设备同步（lan_sync v5）：iroh 1.0（QUIC，n0 中继默认/可自托管）跨网直连；票据一次性邀请配对；同局域网短码配对（host 显示 6 位 PIN + 每 2s UDP 42691 广播邀请快照，guest 常驻监听维护 8s TTL 附近设备表，凭 PIN 走 PairRequest 复用既有拨号/确认/落库/会话流程；跨网络完整票据路径保持不变）；paired_devices 信任表（撤销=静默拒绝）；多设备并发 DeviceLink + 断线退避重连；应用层帧明文（传输加密由 QUIC TLS 承担）。心跳死亡检测委托给 QUIC（conn.closed 监视任务），不做应用层漏 Pong 计数——对 spec §5 的既定偏差。剪贴板捕获即自动推送（文本/链接/颜色/HTML 自动，图片/文件手动，按设备三态偏好，含全局开关与回环抑制；追加复制合并期间不自动推送）。
- 云同步：自托管 API 地址 + 密钥，仅同步分类与保存的文本类条目。
- 旧版快捷动作已停用。保留数据库中的旧表和数据，不自动执行旧命令。
- 多语言界面与签名自动更新（GitHub Releases / Cloudflare R2）。

账户认证、附件/富媒体云同步、高级来源应用识别等仍未做，按产品优先级推进。

## 技术栈

- 唯一桌面入口为 Rust + GPUI。应用和推理进程共享 Cargo 工作区根目录的 `target/`。
- 使用现有图标和原生控件。桌面资源统一放在 `assets/icons/`。不要把表情符号当作界面图标。
- Node.js 用于发布、签名、脚本检查和性能夹具。直接用 Cargo 构建桌面应用无需安装 npm 依赖。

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

- 平台专属行为放在平台层，GPUI 视图负责展示和交互，后台服务通过有类型的结果更新界面。
- 自动剪贴板历史和用户保存到分类的条目是两个不同的产品概念。
- 自托管云同步仅覆盖分类和保存的文本类条目。已配对设备间的发送及自动推送独立受用户偏好控制。
- 分类条目以快照形式持久化，确保它们不会因为历史清理而丢失。
- 按内容哈希对捕获到的文本去重。
- 避免没有明确迁移路径的破坏性文件或数据库迁移。

## Rust 模块布局

- `apps/ipaste-gpui/src/` 包含启动、窗口、键盘、状态和服务编排。启动入口为 `main.rs`，窗口在 `windows/`。预览模式保持数据、系统凭据、剪贴板和热键隔离。
- `crates/ipaste-core/` 存放领域模型、凭据契约和 SQLite 存储。模型放在 `src/model.rs`，持久化放在 `src/store/`。
- `crates/ipaste-platform/` 负责托盘、热键、输入、剪贴板及系统集成。用 `#[cfg(target_os = "...")]` 隔离相关导入和实现。
- `crates/ipaste-ocr/` 管理识别和模型安装。`apps/mocr-engine/` 是独立推理程序，仅在显式启用 `onnx` 时链接 ONNX Runtime。
- `crates/ipaste-sync/src/lan/` 实现设备同步，保持已有线格式和设备身份兼容。桌面端从 `apps/ipaste-gpui/src/sync.rs` 接入。
- `crates/ipaste-updater/` 管理清单、签名和升级。保留稳定版清单、既有安装路径与升级兼容。

## Rust 规范

- 对命令载荷使用带 `serde` 的结构化数据模型。
- 修改共享模型后，验证序列化、存储和迁移兼容性。
- 将 SQLite 访问封装在小型存储层后面。
- 通过结构化错误区分失败原因，面向用户的消息不包含密钥或剪贴板正文。
- 避免让面向界面的命令执行长时间阻塞操作。
- 平台特定的输入模拟应统一放在一个辅助函数后面。
- 在 macOS 上，需要说明直接粘贴依赖辅助功能权限。

## GPUI 交互

- 优先使用计算状态，避免重复保存派生状态。
- 面板内的键盘快捷键应通过明确行为体现可发现性，不要使用大段说明文案。
- 长耗时任务离开界面线程，检查窗口生命周期和任务代次，避免迟到结果覆盖新状态。

## 验证

- Rust 改动运行 `cargo fmt --all -- --check`、`cargo check --locked --workspace --all-targets`、`cargo clippy --locked --workspace --all-targets -- -D warnings` 和 `cargo test --locked --workspace`。
- 脚本改动运行 `npm ci`、`npm run lint` 和 `npm run test:scripts`。
- 用 `cargo run --locked -p ipaste-gpui --bin ipaste-gpui -- --preview --seed-demo` 做隔离界面检查。无参数启动会进入生产模式。
- macOS 专属 cfg 分支在 Windows 上无法编译验证，推送后以 CI macos-15 为准。

涉及界面工作时，需要检查桌面和窄视口表现，并确认文本不会重叠或溢出控件。GUI 交互路径（拖拽排序、快捷预览、右键菜单流等）自动化测试覆盖有限，重大改动合并前需人工冒烟。

## 发布流程

发布新版本时按以下顺序操作：

- 先确认当前分支和工作区状态：`git status --short --branch`。
- 运行 `npm run release`，根据提示输入新版本号。例如当前版本是 `0.9.9` 时，发布输入 `0.10.0`。
- 脚本核对并更新工作区所有成员的 Cargo.toml、根 Cargo.lock、package.json 和 package-lock.json。
- 发版前运行 `npm run build`。Windows x64 与 Apple Silicon 还要验证 `npm run build:mocr-engine`。
- 稳定版保留 `@tauri-apps/cli` 2.11.5 及以上版本作为签名工具。签名的 trusted comment 必须含有匹配的 `version:`，发布前运行 `scripts/verify-updater-signatures.mjs` 校验。
- 暂存并提交本次发布相关改动：`git add -A`，然后 `git commit -m "chore: release v版本号"`，例如 `git commit -m "chore: release v0.10.0"`。
- 创建发布标签：`git tag v版本号`，例如 `git tag v0.10.0`。
- 推送主分支和标签：`git push origin main`，然后 `git push origin v版本号`。
- 发布工作流把 release 建成草稿：矩阵 job 只上传产物，`finalize` job 收齐并校验全部平台的 `.sig`（必须带 `version:`）后才生成 `latest.json`、把草稿转正并置为 latest。任一平台失败时 release 停在草稿，用户不会拿到缺平台的更新清单。
- 某个平台 job 因 runner 网络抖动失败（如 `Connect Timeout Error`）时，在该次 run 上重跑失败 job；产物补齐后在 Actions 手动运行 `Finalize release`（输入 `iPaste-v版本号`）重建清单即可，无需重建其他平台。
- 远端发布工作流由 `v*` 标签触发。推送标签后，需要检查 GitHub Actions 运行结果和发布产物。
