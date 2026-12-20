# iPaste 原生 GPUI 1.0.0 灰度发布、实机冒烟与兼容期后旧目录退役手册

> 范围：本手册对应 `gpui-migration` 分支的双轨阶段。在兼容窗口关闭前，**保留** `src/`、`src-tauri/`、Vue/Vite/Tauri 配置及 `.github/workflows/release.yml`，不得提前删除。

## 1. 双轨版本策略（防 Semver 降级拒绝）

| 轨道 | 包含包 | 当前版本 | 发布 Tag 前缀 | 更新清单路径 | GitHub `latest` |
| --- | --- | --- | --- | --- | --- |
| 原生 GPUI 轨 | `ipaste-gpui`, `ipaste-core`, `ipaste-platform`, `ipaste-ocr`, `ipaste-sync`, `ipaste-updater` | `1.0.0` | `iPaste-gpui-preview-v` / `iPaste-gpui-v` | `native/preview/manifest.json` / `native/latest.json` | 否 |
| 旧 Tauri 桥接轨 | `ipaste` (`package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`) | `1.12.1` | `iPaste-v` | `latest.json` | 是 |

原因：已安装旧版 Tauri 用户处于 `1.12.1`，若将旧 Tauri 轨道强行改写为 `1.0.0`，`tauri-plugin-updater` 与 `ipaste-updater` 会按 Semver 规则将其判为降级（`1.0.0 < 1.12.1`）而拒装。兼容期内维持双轨，待兼容窗口关闭后统一收口到原生 GPUI `1.x` 轨道。

版本维护命令：

```powershell
# 仅升原生 GPUI 轨道（例如 1.0.0 -> 1.0.1）
node scripts/bump-version.mjs --track native

# 仅升旧 Tauri 桥接轨道（例如 1.12.1 -> 1.12.2）
node scripts/bump-version.mjs --track legacy
```

独立原生工作流：[.github/workflows/release-native-gpui.yml](../.github/workflows/release-native-gpui.yml)
- 手动 `workflow_dispatch` 默认 `dry_run=true`（只构建并上传三平台 workflow artifacts，不创建 Release、不写 R2）。
- 正式/预览发布使用独立 Secret `IPASTE_NATIVE_UPDATER_R2_ENDPOINT` 与 `IPASTE_NATIVE_SIGNING_PRIVATE_KEY`，由 `scripts/lib/release-channels.mjs` 强制阻止覆写根目录 `latest.json`。

---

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
# 从 release-native-gpui.yml workflow artifact 下载对应架构的 .app.tar.gz 解压后：
APP_BIN="./iPaste.app/Contents/MacOS/ipaste-gpui"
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
- [ ] **设置窗口**：`Ctrl/Cmd+,` 或底部 `Settings` 按钮打开；左侧 7 个导航项可点击切换，`About` 页显示版本 `1.0.0` 与 `native-gpui-preview` 通道。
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

输出格式：`{"event":"first_interactive_frame","version":"1.0.0","clips_loaded":...,"elapsed_ms":...}`。

---

## 4. 兼容窗口结束后的旧 Vue/Tauri 退役清单（Task 7 — 暂勿执行）

仅当以下前置条件全部满足并获明确批准后才执行：

### 必做前置条件
1. **抽离 `mocr_engine`（关键依赖）**：当前 `mocr_engine`（`src-tauri/src/bin/mocr_engine.rs`）位于 `src-tauri` Cargo 包内。**删除 `src-tauri/` 之前**，必须先将其独立拆分为工作区 crate（如 `crates/mocr-engine` 或 `apps/mocr-engine`），并同步更新根 `Cargo.toml` 与 `.github/workflows/release-native-gpui.yml` 的 sidecar 构建命令（`-p mocr-engine`），确保 Windows x64 与 macOS Apple Silicon 保留本地 Manga-OCR 能力。
2. **三端实机签收**：Windows x64、macOS Intel、macOS Apple Silicon 均完成真实数据交接冒烟、IME 验证、权限/更新回滚验证及 A/B/C 性能签收。
3. **兼容窗口到期**：旧版 Tauri `1.12.x` 桥接期结束，不再需要向旧 `latest.json` 推送桥接更新。

### 到期后移除清单
- 目录：`src/`、`src-tauri/`（确认 `mocr_engine` 已迁出）
- 构建与前端配置：`index.html`、`vite.config.ts`、`tsconfig.json`、`eslint.config.js`、`vitest.config.ts`、Vue/Vite/Tauri npm 依赖与 `package.json` 对应脚本
- 旧 CI/发布流程：`.github/workflows/release.yml` 及 `.github/workflows/ci.yml` 中的旧 Tauri / 前端测试 job
- 发布脚本收敛：移除 `scripts/configure-updater-endpoints.mjs` 及 `scripts/bump-version.mjs`、`scripts/lib/release-channels.mjs` 中的 `legacy-tauri` 分支
- 文档同步：更新 `AGENTS.md`、`README.md` 与多语言 `README.*.md` 为原生 GPUI 架构说明
