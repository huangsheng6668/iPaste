# iPaste 原生桌面发布与旧工程退役记录

2026-12-29 · v1.14.6 工作区 · Windows x64 本地回归

## 1. 桌面入口与更新兼容

[桌面端](../apps/ipaste-gpui/)是唯一应用入口。原 Vue 前端、Tauri 工程和 TypeScript 绑定生成流程已经移除。图标统一来自 [assets/icons](../assets/icons/)。[七个工作区成员](../Cargo.toml)共享根目录的 Cargo.lock 和构建目录。版本由 `npm run release` 统一核对和更新，该命令本身不推送标签。

| 通道 | GitHub Release 标签 | 镜像清单 | 用途 |
| --- | --- | --- | --- |
| `stable` | `iPaste-v<版本>` | `latest.json` | [稳定版流程](../.github/workflows/release.yml)由 `v<版本>` 标签触发，兼容旧客户端的六个平台键 |
| `native-gpui-preview` | `iPaste-gpui-preview-v<版本>` | `native/preview/manifest.json` | 独立预览，按目标三元组提供安装包 |
| `native-gpui` | `iPaste-gpui-v<版本>` | `native/latest.json` | [独立发布流程](../.github/workflows/release-native-gpui.yml)，使用 targets 清单 |

- 旧流水线参数 `legacy-tauri` 仍可解析为 `stable`。稳定版沿用既有更新公钥、版本签名和下载路径。签名使用 `@tauri-apps/cli` 的 signer 子命令。直接构建桌面应用只需要 Rust 和各平台原生依赖。
- Windows 安装包沿用原安装目录和可执行文件名。用户数据目录沿用 `com.ipaste.desktop`，凭据服务沿用 `iPaste`。保留旧进程检查、迁移租约和备份恢复，禁止自动执行或清理旧快捷动作。
- 升级故障时先保留数据库、附件和迁移备份，记录失败阶段。使用隔离副本验证恢复，禁止直接用旧程序打开已迁移的生产库。需要回查旧实现时使用退役前的 Git 历史。

## 2. Windows x64 与 macOS 实机隔离冒烟命令

> 所有以下命令均在隔离临时目录运行，内置 `assert_safe_isolated_data_dir` 护栏会拒绝任何指向 `%APPDATA%\com.ipaste.desktop`、`~/Library/Application Support/com.ipaste.desktop` 等真实用户目录的路径；不会触碰系统凭据、真实剪贴板、全局热键或托盘。

### 2.1 Windows x64（PowerShell 5.1）

```powershell
# 1) 写入 8 条多类型演示数据并启动主面板
.\target\release\ipaste-gpui.exe --seed-demo --data-dir "$env:TEMP\ipaste-gpui-smoke-demo"

# 2) 使用 5,000 条合成夹具验证虚拟列表、搜索与 Side 布局
node scripts/native-migration-bench.mjs --generate --size 5000 --out "$env:TEMP\ipaste-gpui-smoke-5k"
.\target\release\ipaste-gpui.exe --data-dir "$env:TEMP\ipaste-gpui-smoke-5k" --layout side

# 3) 直接打开独立辅助窗口冒烟
.\target\release\ipaste-gpui.exe --window settings --data-dir "$env:TEMP\ipaste-gpui-smoke-demo"
.\target\release\ipaste-gpui.exe --window lan-sync --data-dir "$env:TEMP\ipaste-gpui-smoke-demo"
.\target\release\ipaste-gpui.exe --window update --data-dir "$env:TEMP\ipaste-gpui-smoke-demo"
```

### 2.2 macOS（Intel `x86_64-apple-darwin` & Apple Silicon `aarch64-apple-darwin`）

```bash
# 稳定版使用 iPaste。独立通道产物使用 ipaste-gpui。
APP_BIN="./iPaste.app/Contents/MacOS/iPaste"
"$APP_BIN" --seed-demo --data-dir "/tmp/ipaste-gpui-smoke-demo"

node scripts/native-migration-bench.mjs --generate --size 5000 --out "/tmp/ipaste-gpui-smoke-5k"
"$APP_BIN" --data-dir "/tmp/ipaste-gpui-smoke-5k" --layout side
```

### 2.3 逐窗口人工冒烟清单

- [ ] **主面板**：Top (`560×620`) 与 Side (`720×620`) 布局切换正常（底部 `Layout` 按钮或 `Ctrl/Cmd+L`）。
- [ ] **列表交互**：5k / 50k 夹具下仅渲染可视窗口行，鼠标点击选中、上下方向键滚动不卡顿。
- [ ] **CJK 输入法**：拼音/假名组合期间按 `Escape` 仅取消组合，不清空查询或关窗；非组合态 `Escape` 先清空搜索词、再按才关闭面板。
- [ ] **检索与分类**：中文/日文/英文/代码搜索走后台 worker，不阻塞输入；点击分类标签和类型筛选条计数准确。
- [ ] **查看器**：按 `Space` 打开当前选中条目，确认正文/图片元数据加载正常。
- [ ] **设置窗口**：`Ctrl/Cmd+,` 或底部 `Settings` 按钮打开；检查导航可切换，「关于」页的版本与当前构建一致。
- [ ] **LAN 同步 / 更新弹窗**：`Ctrl/Cmd+Shift+L` 或底部 `Sync` / `Update` 按钮可正常打开与关闭。
- [ ] **退出清理**：关闭全部窗口后进程干净退出，无孤儿后台进程或残留锁文件。

---

## 3. 端到端 A/B/C 性能基准流程

与 Phase 0 基线对比文档：[docs/performance-native-gpui-migration.md](performance-native-gpui-migration.md)。

1. **A（隔离 SQLite 查询基线）**

```powershell
node scripts/native-migration-bench.mjs --bench-sqlite --sizes 1000,5000,50000 --warmup 10 --iterations 100 --json
```

2. **B（5k / 50k 列表交互与常驻内存 RSS）**
   - 用 `--generate --size 50000` 生成夹具后启动 `ipaste-gpui.exe --data-dir <dir>`。
   - 在任务管理器 / Activity Monitor 记录启动静息、快速滚动 10 秒、连续搜索 5 次后的工作集/RSS 与 CPU 峰值。

3. **C（冷启动首帧交互耗时 `--bench-ready-exit`）**

```powershell
# 连续采样 5 次，读取 stdout 单行 JSON 的 elapsed_ms
1..5 | ForEach-Object {
  .\target\release\ipaste-gpui.exe --data-dir "$env:TEMP\ipaste-gpui-smoke-5k" --bench-ready-exit
}
```

输出格式：`{"event":"first_interactive_frame","version":"1.14.6","clips_loaded":...,"elapsed_ms":...}`。

---

## 4. 验收边界

- [x] Windows x64 的 Debug 和 Release 主程序可独立构建。工作区测试验证 7 个成员的原生依赖、资源、升级路径和隔离数据回归。签名测试使用临时密钥，清单验证使用模拟文件。
- [x] 使用 5,000 条合成记录完成离屏绘制、3 次窗口重开和 100 次交互采样。离屏结果只覆盖本机渲染与数据路径。
- [ ] Windows x64、macOS Intel 和 Apple Silicon 分别验证签名安装、旧版升级、权限、真实输入法、跨应用回贴和升级失败恢复。使用专门测试账户和可恢复的数据副本。
- [ ] 独立 [Manga-OCR 推理进程](../apps/mocr-engine/)在 Windows x64 和 Apple Silicon 上用 `cargo build --locked --release -p mocr-engine --features onnx --bin mocr_engine` 链接。准备 `ocr-spike/mocr-onnx` 模型和参考图后执行 `cargo test --locked -p mocr-engine --features onnx --bin mocr_engine -- --ignored`。GPUI 尚未接入 Manga-OCR 调度。
- [ ] macOS 截图与 Vision 仍待接入。旧版快捷动作保持停用。三端实机性能对比和发布签收独立跟踪，源码退役未触发发布。
