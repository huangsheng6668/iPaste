# iPaste 原生 GPUI 迁移性能基线与测量协议

> 下文的旧版路径和命令对应历史提交。当前实现位于 [ipaste-core 存储层](../crates/ipaste-core/src/store.rs)，原生构建及复测见[退役记录](gpui-1.0-rollout-and-retirement.md)。
>
> 日期：2026-12-20 · 分支：`gpui-migration`（基线对照 `main` @ `4919dc5` / v1.12.1）
>
> **重要声明**：本文当前仅包含隔离环境下可复现的**合成数据微基准与 SQLite 查询基线**（用于锚定数据层耗时与验证夹具脚本）。**端到端（E2E）A/B/C 性能数据尚未采集**（需在隔离的 Windows 沙盒/独立账号及 macOS Intel / Apple Silicon 真机上运行）。在真实端到端测量完成前，**不宣称 GPUI 带来任何性能提升**，亦不以微基准替代端到端验收。

---

## 1. 基线版本定义

| 代号 | 含义 | 来源 / 产物状态 |
|---|---|---|
| **A** | 冻结的 v1.12.1（含动作功能） | `main` @ `4919dc5`，需固定 Windows x64 / macOS arm64 / macOS x86_64 发行包并记录 SHA-256（**PENDING**） |
| **B** | 无动作 Tauri 过渡版 | `gpui-migration`（已完成 Task 1.1 动作退役，`b450ecc` / `2829f57`），隔离构建（**PENDING**） |
| **C** | 原生 GPUI 版（v1.14.0） | `gpui-migration`：Windows x64 Release 生产包已编译并完成静态依赖审计（`target/release/ipaste-gpui.exe`，`16,672,256` bytes / 15.90 MiB，SHA-256 `e28cb3e3132823d2946ea58fe0a28a943a78fd9b8c9e95bb5ca51c6b07713d64`，内置 `windows_subsystem = "windows"`、原生剪贴板/托盘/热键/回贴与在线签名更新运行时；隔离目录 `--seed-demo --bench-ready-exit` 首帧可交互事件实测 `version: "1.14.0"`、`clips_loaded: 8`、`elapsed_ms: 446.53`、退出码 `0`）；macOS x86_64/arm64 构建由 GitHub Actions `v1.14.0` 发布矩阵产出，三平台 E2E A/B/C 测量仍为 **PENDING** |

> 迁移报告必须分别给出 **A → B** 与 **B → C** 两组对比，避免把移除“动作”功能的开销降低算作渲染框架收益。

---

## 2. 本机测量环境（Windows x64 隔离微基准）

| 项 | 值 |
|---|---|
| OS | Microsoft Windows 11 专业版 (`10.0.26300`) |
| CPU | 13th Gen Intel(R) Core(TM) i7-13700K |
| 内存 | 63.7 GiB |
| Rust 工具链 | `rustc 1.95.0 (59807616e 2026-04-14)` / `cargo 1.95.0 (f2d3ce0bd 2026-03-21)` |
| Node / npm | `v24.22.0` / `11.19.1` |
| macOS Intel 参考机 | **PENDING（无主机）** |
| macOS Apple Silicon 参考机 | **PENDING（无主机）** |

---

## 3. 合成 1k / 5k / 50k 数据夹具规范

由 [`scripts/native-migration-bench.mjs`](../scripts/native-migration-bench.mjs) 确定性生成（仅使用 Node 24 内置模块，含路径安全护栏，拒绝写入 `%APPDATA%\com.ipaste.desktop`、`%LOCALAPPDATA%\com.ipaste.desktop` 或 `~/Library/Application Support/com.ipaste.desktop`）：

- **Schema**：与 `src-tauri/src/store/migrations.rs` 一致（`clips`、`idx_clips_last_captured_at_dt`、`categories`、`category_items`、`idx_category_items_unique_clip`、`idx_category_items_category`、`settings`、`paired_devices`、`sync_tombstones`、`clips_fts` trigram 外部内容表与增删改触发器、`migrated_clips_fts='1'`）。
- **数据分布（零真实剪贴板/凭据）**：
  - 80% `text`（英文/中文/代码片段，其中 5% 为约 8KB 长文本）
  - 10% `link`（`https://example.invalid/docs/clip-*`）
  - 5% `color`（十六进制色值）
  - 5% `image`（指向 `<out>/clip-images/` 内确定性生成的 64×64 合成 PNG）
  - 5 个分类 × 20 条已保存分类快照（含专用关键词 `catfallback-alpha-*` 供历史无命中回退测试）
  - 可选 `--with-legacy-actions`：附加 v1.12.1 `automations` 与 `automation_runs` 合成旧表，用于升级无损保留演练。

复现命令示例（生成到临时隔离目录）：

```powershell
node scripts/native-migration-bench.mjs --generate --size 1000 --out "$env:TEMP\ipaste-fixture-1k"
node scripts/native-migration-bench.mjs --generate --size 5000 --out "$env:TEMP\ipaste-fixture-5k"
node scripts/native-migration-bench.mjs --generate --size 50000 --out "$env:TEMP\ipaste-fixture-50k"
```

---

## 4. 已实测的隔离数据层与前端微基准（2026-12-20，分支 `gpui-migration`）

### 4.1 隔离 SQLite 查询基准（1k / 5k / 50k）

命令：`node scripts/native-migration-bench.mjs --bench-sqlite --sizes 1000,5000,50000 --warmup 10 --iterations 100`

查询口径直接对齐 `src-tauri/src/store/clips.rs` 的 `clip_page_counts_with_conn`、`query_clips_page_with_conn` 与 `search_with_fallback`（每次在独立临时目录建库、只读打开、结束后清理）：

| 规模 | 查询场景 | 样本数 | p50 (ms) | p95 (ms) | mean (ms) | max (ms) | 失败数 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 1,000 | `first_page_20`（空搜索首页 + 计数） | 100 | 0.275 | 0.556 | 0.350 | 0.764 | 0 |
| 1,000 | `search_fts_hit`（FTS5 trigram 命中） | 100 | 1.191 | 1.799 | 1.300 | 2.114 | 0 |
| 1,000 | `search_short_like`（2 字中文 LIKE 回退） | 100 | 0.897 | 1.490 | 0.988 | 1.728 | 0 |
| 1,000 | `search_no_match_category_fallback`（历史无命中 → 分类回退） | 100 | 0.198 | 0.390 | 0.231 | 0.581 | 0 |
| 5,000 | `first_page_20` | 100 | 3.371 | 4.169 | 3.486 | 5.058 | 0 |
| 5,000 | `search_fts_hit` | 100 | 8.878 | 11.651 | 9.134 | 13.446 | 0 |
| 5,000 | `search_short_like` | 100 | 7.036 | 11.904 | 8.081 | 12.252 | 0 |
| 5,000 | `search_no_match_category_fallback` | 100 | 0.654 | 1.168 | 0.749 | 1.532 | 0 |
| 50,000 | `first_page_20` | 100 | 43.137 | 73.374 | 48.393 | 81.985 | 0 |
| 50,000 | `search_fts_hit` | 100 | 83.146 | 118.016 | 90.333 | 132.864 | 0 |
| 50,000 | `search_short_like` | 100 | 68.210 | 83.180 | 70.250 | 97.306 | 0 |
| 50,000 | `search_no_match_category_fallback` | 100 | 15.323 | 22.744 | 16.661 | 27.962 | 0 |

> 观察：50k 规模下 `first_page_20` p95 达 73.4ms、`search_fts_hit` p95 达 118.0ms，说明 50k 历史库的查询和搜索必须在后台工作线程异步执行并配合请求代次取消（与设计稿 §3、§6.2 一致），不得阻塞 GPUI 主线程。

### 4.2 前端 Vitest 微基准（无动作 `gpui-migration`）

命令：`npx vitest bench --run`（Vitest v3.2.7）

| 用例 | hz | mean (ms) | p75 (ms) | p99 (ms) | rme | samples |
|---|---:|---:|---:|---:|---:|---:|
| `ordering > compareSortOrder × 100 categories` | 8,528.88 | 0.1172 | 0.1083 | 0.2393 | ±1.03% | 4,265 |
| `ordering > orderCategoryItemsByIds 500 items` | 1,067.11 | 0.9371 | 1.1730 | 1.6056 | ±2.53% | 534 |
| `clipSearch > filter 1k clips, matching query` | 993.57 | 1.0065 | 1.2744 | 1.8513 | ±2.97% | 497 |
| `clipSearch > filter 5k clips, no match` | 157.97 | 6.3304 | 7.4876 | 11.4214 | ±6.87% | 80 |

### 4.3 Rust Store 计时护栏测试（无动作 `gpui-migration`）

命令：`cargo test --locked --manifest-path src-tauri/Cargo.toml list_clips_first_page` 及 `search_with_fallback_5k_under_1000ms`

| 测试用例 | 阈值 | 结果 |
|---|---|---|
| `store::clips::tests::list_clips_first_page_1k_under_250ms` | < 250 ms | PASS |
| `store::clips::tests::list_clips_first_page_5k_under_750ms` | < 750 ms | PASS |
| `store::clips::tests::search_with_fallback_5k_under_1000ms` | < 1000 ms | PASS |

---

## 5. 端到端（E2E）A/B/C 测量协议与验收门槛（PENDING 真机实测）

每平台每版本（A / B / C）在**同一参考设备、相同电源模式、相同显示器/刷新率、相同合成库副本**下交替测量，严禁读取真实用户剪贴板、真实 `%APPDATA%\com.ipaste.desktop` 或真实 keyring：

- **样本量要求**：冷启动 ≥ 20 次独立进程启动；高频交互预热后 ≥ 100 次；常驻资源在隐藏后稳定 10 分钟采样（分别测空文本、4K 图、同步关/开、OCR 释放后，含进程树内 WebView / sidecar 私有内存，GPU 单列）。
- **初始建议阈值（待 M0 实测噪声校准后冻结，禁止事后修改）**：
  - 热唤起 p95：较 A 降低 ≥ 20%；冷启动不慢于 A 超过 5%（空白帧不计）。
  - 5k 搜索命中 / 无命中回退 p95：较 A 降低 ≥ 20%；50k 记录尾延迟、取消与 UI 响应性。
  - 10 分钟隐藏常驻内存：较 A 降低 ≥ 20%；空闲 CPU 不增加超过 0.2 个百分点，无持续无效重绘。
  - 回贴（Enter → 测试接收端收到）、截图热键 → 可框选、同引擎 OCR p95：不退化超过 5%；连续 100 次唤起/回贴零误投、零重复。
  - 切换总门槛：三目标各自在「唤起、搜索、常驻」三项中至少两项达到 ≥ 20% 改善，剩余一项相对 A 和 B 均不退化超过 5%。

### E2E 记录表（当前全部待测）

| 观测点 | Windows x64 (A / B / C) | macOS Intel (A / B / C) | macOS Apple Silicon (A / B / C) | 噪声校准门槛 |
|---|---|---|---|---|
| 冻结 v1.12.1 产物 SHA-256 | PENDING | PENDING | PENDING | — |
| 冷启动 → 首个可交互列表 (p50 / p95, n≥20) | PENDING | PENDING | PENDING | PENDING |
| 热键唤起 → 首个可输入正确帧 (p50 / p95, n≥100) | PENDING | PENDING | PENDING | PENDING |
| 5k 搜索命中 / 无命中回退 (p50 / p95, n≥100) | PENDING | PENDING | PENDING | PENDING |
| 50k 搜索尾延迟与取消响应 (p50 / p95, n≥100) | PENDING | PENDING | PENDING | PENDING |
| 10 分钟隐藏常驻内存 / 空闲 CPU | PENDING | PENDING | PENDING | PENDING |
| 确认回贴延迟与 100 次零误投 | PENDING | PENDING | PENDING | PENDING |
| 截图快捷键 → 可框选 / 同引擎 OCR | PENDING | PENDING | PENDING | PENDING |
