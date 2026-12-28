# iPaste

> 本地优先、键盘友好的桌面剪贴板管理器。把临时复制变成可搜索、可整理、可再次使用的工作流。

**语言:** [English](README.md) | 简体中文 | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

iPaste 常驻系统托盘，在本机记录剪贴板历史。你可以用全局快捷键快速唤出面板，搜索旧内容，回车粘贴，也可以把常用片段保存到分类里长期复用。

它适合经常在聊天、浏览器、终端、设计工具、笔记和代码编辑器之间切换的人：复制过的链接、命令、色值、提示词、回复模板、截图文字，不必再靠临时文件或反复翻聊天记录找回来。

![iPaste 桌面预览](docs/assets/ipaste-app-preview.jpg)

## 特性

> 当前桌面端使用 GPUI。截图和本地 OCR 目前仅支持 Windows。macOS Vision、Manga-OCR 和旧版快捷动作尚未接入。详见[稳定性优化计划](docs/gpui-stabilization-plan.md)。

- 本地优先：剪贴板历史存储在当前设备的本地 SQLite 数据库中。
- 使用 <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> 或 <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> 唤出面板。可在设置里自定义快捷键。
- 多类型记录：支持文本、链接、颜色、HTML 片段、图片和文件类剪贴板内容。
- 搜索与键盘操作：面板为快速查找和回车粘贴优化，适合高频使用。
- 保存分类：把常用片段保存为分类条目，用于代码片段、命令、地址、回复模板和提示词。
- 在 Windows 上按 `Ctrl+Shift+O` 框选屏幕区域，识别结果会在独立窗口中显示。
- 图片查看：支持图片预览、缩放、旋转、复制回剪贴板，以及 OCR 文本提取。
- Windows 支持本地 PaddleOCR 和 OpenAI 兼容的识别服务。
- 追加复制：可把多次文本复制临时合并为一个片段，适合收集多段资料。
- 跨设备同步：两台设备交换一次性邀请票据即可跨互联网互信，剪贴板内容端到端加密直传（QUIC + NAT 打洞，打洞失败经中继转发密文），无需云账号；支持多设备管理、撤销与自动重连。
- 可配置偏好：支持历史保留时长、面板布局、打开行为、全局快捷键（面板与 OCR）、语言和 OCR 引擎配置。
- 可选自托管同步：只同步保存分类和已保存的类文本内容，原始剪贴板历史始终留在本机。
- 应用会校验更新包的签名和版本。发布产物通过 GitHub Releases 或 Cloudflare R2 分发。

## 下载

前往 [Releases](https://github.com/huangsheng6668/iPaste/releases/latest) 下载最新版本。

当前发布流程面向：

| 平台 | 架构 | 说明 |
| --- | --- | --- |
| Windows | x64 | 原生 GPUI 安装包，无需 WebView2。 |
| macOS | Apple Silicon | 自动粘贴需要授予辅助功能权限。 |
| macOS | Intel | 自动粘贴需要授予辅助功能权限。 |

当前发布目标为 macOS 和 Windows。

### macOS：提示「已损坏，无法打开」

iPaste 的 macOS 安装包目前尚未经过 Apple 公证，从浏览器下载后可能被 Gatekeeper 拦截，提示「iPaste 已损坏，无法打开。你应该将它移到废纸篓」。

这不是文件损坏，应用可以正常使用。推荐用一键安装脚本（自动拷贝应用到 /Applications 并清除隔离标记）：

```bash
bash <(curl -fsSL https://github.com/huangsheng6668/iPaste/releases/latest/download/install-macos.sh)
```

也可以手动把应用拖入 /Applications 后执行：

```bash
xattr -dr com.apple.quarantine /Applications/iPaste.app
```

已安装的用户请优先使用应用内的「检查更新」——更新包不受 Gatekeeper 限制。

### macOS 权限说明

自动粘贴需要「辅助功能」权限。在「系统设置 → 隐私与安全性 → 辅助功能」中启用 iPaste，再完全退出并重新启动应用。如果升级后权限失效，可以先移除 iPaste，再重新添加并启用。

## 快速上手

1. 启动 iPaste，它会常驻托盘并开始监听剪贴板。
2. 像平时一样复制文本、链接、颜色或图片。
3. 按 <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> 或 <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> 唤出面板。
4. 搜索、选择条目，然后按回车粘贴回当前应用。
5. 在 Windows 上按 `Ctrl+Shift+O` 框选截图，识别成功后可从结果窗口复制文字。
6. 对长期复用的内容，保存到分类并按自己的工作流整理。

Windows 本地图片识别需要先在设置中下载 PaddleOCR 模型。

Windows GPUI 版在「设置 → OCR」中分别管理快速和精确模式的模型。下载时可以点「取消下载」。切换精度或关闭设置窗口也会请求取消，正在等待网络响应时可能需要等到请求返回或超时。删除只影响当前模式，按 Esc 可退出确认。

## 隐私与数据

iPaste 的默认模型是本地优先。

- 自托管云同步不包含自动捕获的历史。已配对设备间可单独开启自动推送。
- 本地数据保存在系统应用数据目录下的 SQLite 数据库中。
- 跨设备同步在你自己的设备间跨互联网直接传输内容。互信由一次性邀请票据建立，传输由 QUIC TLS 端到端加密（NAT 打洞失败时中继仅转发密文），无需云账号。
- 启用云同步时，只同步分类和已保存的文本、链接、颜色、HTML 内容。
- 图片和文件片段目前不在云同步载荷中。
- 云同步需要你自己配置 API 地址和 API Key。
- 更新器会在安装前校验已签名的发布产物。

如果你的剪贴板经常包含密码、密钥、客户资料或公司内部内容，请在使用任何剪贴板管理器前确认团队安全规范。

## 平台支持

| 平台 | 状态 | 备注 |
| --- | --- | --- |
| macOS | 已支持 | 自动粘贴需要辅助功能权限。 |
| Windows | 已支持 | 本地 OCR 可下载快速或精确模型。 |
| Linux | 暂未支持 | 当前没有正式发布和完整验证。 |

## 开发

桌面应用使用 Rust、GPUI 和 SQLite。[CI](.github/workflows/ci.yml) 使用 Rust 1.95.0。Windows 需要 MSVC 构建工具、Windows SDK 和 LLVM，macOS 需要 Xcode Command Line Tools。首次构建可能需要下载原生依赖。

在仓库根目录执行以下命令。预览使用隔离数据，不占用全局快捷键，也不访问生产凭据或剪贴板。无参数启动会打开正式用户数据目录。

```bash
cargo run --locked -p ipaste-gpui --bin ipaste-gpui -- --preview --seed-demo
cargo build --locked --release -p ipaste-gpui --bin ipaste-gpui
```

发布工具、脚本测试和性能夹具使用 Node.js 22 和 npm。运行 `npm ci` 后，`npm run dev` 启动隔离预览，`npm run build` 构建发布版可执行文件。正式安装包由发布工作流生成。为兼容已安装客户端，稳定版沿用原有签名工具和清单格式。

| 路径 | 职责 |
| --- | --- |
| [apps/ipaste-gpui](apps/ipaste-gpui/) | 桌面窗口、键盘交互、状态管理与系统服务编排 |
| [apps/mocr-engine](apps/mocr-engine/) | 独立 Manga-OCR 进程，显式启用 `onnx` 时构建 |
| [crates](crates/) | 核心模型与存储、平台集成、OCR、同步和签名更新 |
| [assets/icons](assets/icons/) | 应用、托盘和安装器共用图标 |
| [scripts](scripts/) | 发布、模型资源与性能测量工具 |

### 控制 Rust 构建占用

从仓库根目录构建，桌面端和独立推理程序共用根目录的 `target/`。相同命令会复用已编译的依赖。切换工具链、目标平台或包的功能组合可能产生另一组文件。

```bash
cargo build --locked -p ipaste-gpui --bin ipaste-gpui
cargo test --locked --workspace
```

开发与测试默认关闭增量编译，只为工作区代码保留调试行号。修改代码后重编译可能稍慢。需要查看局部变量时，可在当前终端临时设置 `CARGO_PROFILE_DEV_DEBUG=2`。Release 配置独立。

切换分支或工具链后，如需回收开发和测试缓存，可在停止构建后用 `cargo clean --profile dev --dry-run` 预览，去掉 `--dry-run` 才会执行清理。这会清除 Debug 可执行文件和构建脚本下载的依赖，Windows 上下次构建可能要重新下载 MNN。离线时请保留这些缓存。

## 工作原理

### 剪贴板捕获

Rust 服务监听系统剪贴板，将内容规范化后写入 SQLite，通知 GPUI 面板刷新。文本按内容哈希去重，图片保存在本地应用数据目录。

### 应用片段

从 iPaste 粘贴时，应用会先把选中的片段写回系统剪贴板，再触发平台粘贴快捷键。macOS 上的直接粘贴步骤需要辅助功能权限。

### GPUI 主面板与窗口

- 面板在前台时，按全局热键可隐藏。面板在后台时，热键会调回原窗口，保留搜索词和当前选择。直接点回失焦的窗口后，如无法确认粘贴目标，操作会退回到仅复制。
- 在「设置 → 通用 → 唤起默认页签」选择「记忆上次」，关闭面板后再打开会回到上次分类。记忆只在本次运行期间有效。分类已移除时回到历史。
- 重复打开设置、设备同步或更新窗口会调回已打开的窗口。录制快捷键时切走窗口会取消录制并恢复全局热键。如果系统托盘创建失败，关闭所有窗口会退出 iPaste。

### GPUI 捕获与登录启动

- 点主面板「暂停捕获」、使用托盘菜单，或按 `Ctrl/Cmd+Shift+P` 暂停和恢复。暂停会结束追加复制，关闭再打开面板仍保持暂停。恢复时跳过暂停期间的剪贴板内容。检测到新的复制之前，已配对设备也无法索取当前内容。重新启动应用后恢复捕获。
- 在「设置 → 通用 → 登录时启动」中开启或关闭登录启动。启用后，登录时 iPaste 会在托盘运行。隔离预览不会修改系统启动项。

### GPUI 图片识别

Windows 上在图片查看器点「本地识别」或按 `O`，可识别当前方向的整张图片。缩放和平移不影响识别区域。选择「云端识别」会把图片发给设置中已配置的 OCR 服务。结果在独立窗口中显示，点击「复制」才会写入剪贴板。

### 保存分类

在 GPUI 主面板选中历史片段，点「存入分类」或按 `Ctrl/Cmd+S`，再选择已有分类或新建分类。同一分类中的相同内容只保存一次。保存的快照独立于原记录，删除历史或历史过期后仍可使用。「移出分类」只移除当前分类中的快照。

- 点「管理分类」或按 `Ctrl/Cmd+Shift+M` 查看全部分类。用 ↑ ↓ 选择，Enter 打开，E 编辑名称和颜色，`Ctrl/Cmd+↑ ↓` 调整顺序。
- 按 `Ctrl/Cmd+N` 新建分类。编辑时用 Tab 切换颜色，Enter 保存，Esc 返回。
- 按 `Ctrl/Cmd+P` 切换选中条目的置顶状态。置顶的历史记录不会自动过期，分类快照可单独置顶。

### 云同步

桌面应用可以在偏好设置中配置 API 地址和 API Key，连接到自托管的 iPaste 同步 API。同步范围包括分类和已保存的类文本分类条目。同步服务源码待就绪后开源。

### 跨设备同步

GPUI 主面板中，选中历史片段或分类快照，点击「发送…」或按 `Ctrl/Cmd+Shift+S`。选择一台在线的已配对设备，按 Enter 或点「发送」。按 R 可刷新设备列表。加入发送队列后，仍需在接收端确认是否收到。当前 GPUI 入口一次发送一个片段。等待对方确认配对时仍可管理已有设备，配对完成后即可继续操作。

配对时一台设备生成邀请，另一台设备凭邀请加入。双方确认后建立信任。可随时撤销配对，自动推送可按设备或全局关闭。

### 截图 OCR

Windows 上按 `Ctrl+Shift+O`，拖动选择识别区域。截图识别成功后会自动复制文本。如果期间已复制其他内容，新内容会保留。可以在结果窗口切换语言或引擎，重新识别同一张截图。使用云端引擎时，图片会发送至你配置的服务。

## 贡献

提交前请运行以下检查。

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
npm ci
npm run lint
npm run test:scripts
```

请保持项目本地优先、尊重隐私，并谨慎处理任何会同步用户数据的改动。较大的功能建议先开 Issue 讨论边界和交互。

## 许可证

本项目采用 Apache License 2.0 许可。详见 [LICENSE](LICENSE) 和 [NOTICE](NOTICE)。

再分发时请保留许可证、版权和 NOTICE 信息；修改过的文件需要说明改动。
