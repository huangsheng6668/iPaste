# OCR model assets (paddle / PP-OCRv5 mobile)

Operational manual for preparing, verifying, staging, and publishing the
Windows OCR engine assets consumed by the iPaste installer v2
(`crates/ipaste-ocr/src/installer/source.rs`). Everything under `ocr-spike/` is
**gitignored local staging**; only this directory (`scripts/ocr-models/`) is
committed.

## 1. Model provenance

No conversion was performed. The `.mnn` models are pre-converted artifacts
taken verbatim from the rust-paddle-ocr repository:

- Source: <https://github.com/zibo-chen/rust-paddle-ocr>
- Pinned commit: `2d0a7e582b955cc6627091765560a78776bcce5c` (2026-08-05,
  verified with `git log -1` on the local clone)
- License verification: the repo's `LICENSE` file at that commit is the
  **Apache License 2.0** text (full license with instructions appendix;
  copyright line is the unfilled template). Redistribution of the model files
  is therefore permitted under Apache-2.0 (keep attribution + license notice —
  this README and the release notes serve that purpose).
- Underlying models: PaddleOCR PP-OCRv5 mobile det/rec, also Apache-2.0
  (PaddlePaddle project).

Re-acquisition (if the local clone is gone):

```bash
git clone https://github.com/zibo-chen/rust-paddle-ocr
cd rust-paddle-ocr && git checkout 2d0a7e582b955cc6627091765560a78776bcce5c
# then copy from models/ per the mapping table below
```

### File manifest (recomputed 2026-08-19, this table is authoritative)

| Published as | Source file in repo `models/` | Bytes | sha256 |
| --- | --- | ---: | --- |
| `paddle/fast/det.mnn` | `PP-OCRv5_mobile_det_fp16.mnn` | 2,439,100 | `617b5228b101275594f96ebb6ae7662fd1618bcf8e84b0ffde1cf3b48e754951` |
| `paddle/fast/rec.mnn` | `PP-OCRv5_mobile_rec_fp16.mnn` | 8,371,960 | `ff03e4204260325eabe9f4eae0ec8cc6b79b8a97a8e38a5292ba69cf02a689fc` |
| `paddle/fast/ppocr_keys_v5.txt` | `ppocr_keys_v5.txt` | 74,008 | `f2ed6bb20a850ce4767fa9b4622d9b282985ab7f0ea8f8c11abd790ca6d2ff94` |
| `paddle/best/det.mnn` | `PP-OCRv5_mobile_det.mnn` | 4,760,244 | `326f846bb5c903282e116ea089e8796b67921586726cca9457730436a79684c3` |
| `paddle/best/rec.mnn` | `PP-OCRv5_mobile_rec.mnn` | 16,531,596 | `c809800b09263a8d18c678c211e470ffc464cbb33db2e6bde0244766f3feb0db` |
| `paddle/best/ppocr_keys_v5.txt` | `ppocr_keys_v5.txt` | 74,008 | same as fast (identical file) |

Notes:

- `fast` = fp16 quantized, `best` = fp32. Totals match the installer fallback
  constants: fast 10,885,068 B and best 21,365,848 B
  (`OCR_FAST_TOTAL_BYTES` / `OCR_BEST_TOTAL_BYTES`).
- The charset is `ppocr_keys_v5.txt` (18,382 lines) — **not**
  `ppocr_keys_v1.txt`; v1 belongs to PP-OCRv4 and produces wrong output with
  v5 models.

## 2. Smoke verification (2026-08-19, real-screenshot class images)

Images: three dense 1920-px-class renders produced with PowerShell
`System.Drawing` (Task 0's method, scaled up), reproducible via
`ocr-spike/smoke/render-images.ps1`:

- `browser.png` 1920x1080 — browser chrome (address bar with URL) + Chinese
  news article: headline, meta line, 5 wrapped paragraphs
- `editor.png` 1920x1080 — dark-theme code editor: title/menu/tab bars, line
  numbers, 37 lines of syntax-colored Rust with Chinese comments, status bar
- `document.png` 1920x1300 — mixed zh/en product document: title, headings,
  paragraphs, bullet list, bordered table

Run: `ocr-spike/target/release/ocr_spike.exe <models-dir> <image…>` — 3 runs
per image (cold + 2 warm), engine init measured separately.

| Image (items) | Precision | engine_new | runs (cold/warm/warm) |
| --- | --- | ---: | --- |
| browser.png (17) | fp16 (fast) | 7 ms | 1220 / 1175 / 1149 ms |
| browser.png (17) | fp32 (best) | 14 ms | 1273 / 1152 / 1183 ms |
| editor.png (91) | fp16 (fast) | 7 ms | 1037 / 959 / 969 ms |
| editor.png (91) | fp32 (best) | 14 ms | 1056 / 1011 / 1009 ms |
| document.png (34) | fp16 (fast) | 8 ms | 1205 / 1106 / 1135 ms |
| document.png (34) | fp32 (best) | 13 ms | 1089 / 1046 / 1084 ms |

Observations (dev-class Windows x64 desktop, release build):

- Detection counts identical between fp16 and fp32 on all three images;
  recognized text differs on a handful of lines only in trivial ways
  (whitespace around `=`, a single small gutter digit). Sample from
  browser.png fp16, conf 0.987–0.999:
  `https://www.techdaily.cn/ai/2026-08-19/104293.html`,
  `多模态大模型加速落地：2026年产业智能化趋势展望`,
  full wrapped Chinese paragraph lines with correct bboxes.
- Warm per-image time is ~0.96–1.2 s for dense 1920x1080–1300 screenshots;
  fp16 ≈ fp32 here (detection stage dominates). Comfortably below the
  interactive OCR budget.
- On the densest 19 px document lines both precisions occasionally dropped a
  character (e.g. `能力`→`能`, `体积大`→`体积`) at conf ≥ 0.95; coordinates
  stayed sane. Real-world screenshots are usually rendered at larger glyph
  sizes than this stress case.

### 2.1 Supplement (2026-08-19): real screen captures

The images above are synthetic `System.Drawing` renders. This supplement
re-ran the smoke on **real captures of the physical screen** (the case the
review flagged: actual ClearType subpixel rendering, live desktop furniture,
scale variance). Methodology:

- Primary display 2560x1440, 96 DPI (100% scaling), captured full-screen via
  PowerShell `System.Windows.Forms` + `Graphics::CopyFromScreen`. Reproducible:
  content sources + `capture.ps1` under `ocr-spike/smoke/real/src/`
  (gitignored); raw logs under `ocr-spike/smoke/real/out-*.txt`. Apps were
  launched with isolated temp profiles (`--user-data-dir`) and killed after
  capture; captures include the real taskbar/desktop, as a user screenshot
  would.
- `zh-paragraph.png` — Chrome (100% scale) rendering local
  `src/zh-paragraph.html`: browser chrome + Chinese news article (headline,
  meta line, 5 justified 17 px paragraphs in Microsoft YaHei, pull quote).
- `en-ui.png` — VS Code (fresh English-UI profile) maximized on
  `scripts/ocr-models/build-manifest.mjs` + `README.md`: menu bar,
  breadcrumbs, explorer sidebar, line numbers, dense syntax-colored code,
  status bar, minimap.
- `mixed-zh-en.png` — Chrome with `--force-device-scale-factor=1.5`
  (emulated 150% display scaling — DPI/scale variance) rendering
  `src/mixed-doc.html`: zh+en release notes with bullets and a bordered table.

| Image (items fp16/fp32) | Precision | engine_new | runs (cold/warm/warm) |
| --- | --- | ---: | --- |
| zh-paragraph.png 2560x1440 (82/86) | fp16 (fast) | 7 ms | 1360 / 1454 / 2164 ms |
| zh-paragraph.png | fp32 (best) | 14 ms | 1522 / 1431 / 2215 ms |
| en-ui.png 2560x1440 (140/137) | fp16 (fast) | 13 ms | 2090 / 1952 / 2030 ms |
| en-ui.png | fp32 (best) | 22 ms | 2005 / 2040 / 1973 ms |
| mixed-zh-en.png 2560x1440 (32/32) | fp16 (fast) | 11 ms | 898 / 863 / 829 ms |
| mixed-zh-en.png | fp32 (best) | 23 ms | 941 / 864 / 871 ms |

(Timings taken on the live interactive desktop — warm-run variance such as
zh 2164 ms reflects background load, not the engine.)

Quality vs the synthetic baseline:

- **zh**: body text conf 0.994–0.999 including full-width justified
  paragraphs and the pull quote; browser chrome read correctly (tab title,
  `file:///…zh-paragraph.html` address bar at 0.989). No ClearType-fringe
  garbling on document text. fp16 vs fp32 differ only in tiny desktop marks
  (fp32 picked up 4 more tray/glyph items) and one comma on a small foreign
  window title captured at the screen edge.
- **en**: English UI (File/Edit/View/Go/Run/Terminal/Help) conf 0.99–1.00;
  code lines up to conf 0.998, e.g. `import { createHash } from
  "node:crypto";` at 0.958. Sub-0.90 items are 27–35 px icon furniture
  (sidebar chevrons read as `1`/`11`, activity-bar icons as letters), not
  lost text. Small ~14 px chrome text shows case glitches: `OCR`→`ocR`,
  `JSON`→`JsoN`, `JS`→`Js`.
- **mixed @150%**: fastest and cleanest (0.83–0.94 s) — larger effective
  glyphs from the emulated 150% scaling improve both speed and accuracy;
  full document read end-to-end at conf ≥ 0.94, zh bullets and table cells
  intact. Residual slips on small cells: `DPI`→`DPl`, `ms`→`mS`, one
  `full screen`→`full creen`, and `96 MB` degraded to `M` (conf 0.61). The
  only fp16/fp32 text diff in the document body was a space.
- **fp16 vs fp32**: on real captures item counts differ slightly
  (82/86, 140/137, 32/32) — entirely on tiny/low-contrast UI marks; document
  text is effectively identical. Confirms Task 0's fp16≈fp32 finding under
  real rendering.
- Real vs synthetic: real screens carry more detectable furniture
  (en-ui 140 items vs 91 synthetic) and run longer (en-ui ~2.0 s vs ~1.0 s
  synthetic) yet stay within the interactive OCR budget. PNG captures are
  lossless, so no compression artifacts were exercised; the small-text case
  glitches above (`l`/`I`/`s`/`S`) are the realistic residual error mode.

## 3. Staging layout and regeneration

`ocr-spike/staging/` mirrors the published R2 key structure exactly
(`baseUrl + file.path` must resolve to the uploaded object):

```text
ocr-spike/staging/
├── paddle/
│   ├── fast/  det.mnn  rec.mnn  ppocr_keys_v5.txt   (fp16)
│   └── best/  det.mnn  rec.mnn  ppocr_keys_v5.txt   (fp32)
└── manifests/
    ├── ipaste-ocr-windows-x64-fast.json
    └── ipaste-ocr-windows-x64-best.json
```

Regenerate staging from the spike models, then build both manifests:

```bash
# from the repo/worktree root
mkdir -p ocr-spike/staging/paddle/fast ocr-spike/staging/paddle/best ocr-spike/staging/manifests
cp ocr-spike/models/det.mnn ocr-spike/models/rec.mnn ocr-spike/models/ppocr_keys_v5.txt ocr-spike/staging/paddle/fast/
cp ocr-spike/models/fp32/det.mnn ocr-spike/models/fp32/rec.mnn ocr-spike/models/fp32/ppocr_keys_v5.txt ocr-spike/staging/paddle/best/

node scripts/ocr-models/build-manifest.mjs --dir ocr-spike/staging --mode fast \
  --base-url "$IPASTE_OCR_R2_BASE_URL" --engine-version 2.0.0 \
  --out ocr-spike/staging/manifests/ipaste-ocr-windows-x64-fast.json
node scripts/ocr-models/build-manifest.mjs --dir ocr-spike/staging --mode best \
  --base-url "$IPASTE_OCR_R2_BASE_URL" --engine-version 2.0.0 \
  --out ocr-spike/staging/manifests/ipaste-ocr-windows-x64-best.json
```

The manifests currently staged in `ocr-spike/staging/manifests/` were built
with the placeholder `--base-url https://placeholder.invalid/ocr/` because the
production `IPASTE_OCR_R2_BASE_URL` is a CI secret. **Step 1 of publishing
below regenerates them with the real URL** — sha256/size/path fields are
production-real either way; only `baseUrl` changes.

### Manifest contract (must keep passing `validate_model_manifest`)

- `engine.id` = `"paddle"`, `engine.platform` = `"windows-x64"`,
  `engine.mode` = `fast|best` matching the requested mode
- `engine.baseUrl` starts with `https://` and ends with `/` (installer
  concatenates `baseUrl + file.path`)
- `files[].role` ∈ {`det-model`, `rec-model`, `charset`};
  `files[].name` has no `/`, `\`, `..`; `files[].path` = `paddle/{mode}/<name>`
  (also the on-disk layout read back by `paddle_model_paths_under`)
- `size` exact bytes, `sha256` lowercase hex; `archive` / `installDir` /
  `entries` fields omitted entirely (v2 = bare file downloads)
- JSON field names are camelCase (`baseUrl`) per the serde structs in
  `crates/ipaste-ocr/src/installer/source.rs`

## 4. Publishing procedure

Automated path: `.github/workflows/publish-ocr-assets.yml` (workflow_dispatch,
plus push to main touching `scripts/ocr-models/**`) runs this whole procedure
with **zero secrets** — hosting is GitHub Pages, publishing is GITHUB_TOKEN.
Manual equivalent below. **Never delete the v1 assets**
(`ipaste-ocr-windows-v1` release and old R2 `ipaste-ocr-*` objects) — rollback
depends on them.

**Release gate.** No Windows app release may be cut until the v2 manifests are
live (a released build without published v2 assets loses OCR entirely: the
installer rejects the old v1 manifests via `validate_model_manifest`, and the
paddle model objects do not exist at any reachable URL). During publish-day QA,
the `IPASTE_OCR_R2_BASE_URL` runtime override (read in `env_ipaste_ocr_r2_base_urls`,
`apps/ipaste-gpui/src/ocr_runtime.rs`) points a dev build at a preview URL.

Hosting: a dedicated orphan branch `ocr-assets` (layout `ocr/paddle/{mode}/…`
+ `ocr/ipaste-ocr-windows-x64-{mode}.json`) is the GitHub Pages source, served
at `https://huangsheng6668.github.io/iPaste/ocr/`. The manifests' `baseUrl`
points there; the GitHub Release `ipaste-ocr-windows-v2` keeps the two
manifest JSONs under their installer-fetched names as fallback plus flattened
archival model copies.

### Step 1 — regenerate manifests with the Pages base URL

```bash
node scripts/ocr-models/build-manifest.mjs --dir ocr-spike/staging --mode fast \
  --base-url "https://huangsheng6668.github.io/iPaste/ocr/" --engine-version 2.0.0 \
  --out ocr-spike/staging/manifests/ipaste-ocr-windows-x64-fast.json
node scripts/ocr-models/build-manifest.mjs --dir ocr-spike/staging --mode best \
  --base-url "https://huangsheng6668.github.io/iPaste/ocr/" --engine-version 2.0.0 \
  --out ocr-spike/staging/manifests/ipaste-ocr-windows-x64-best.json
```

### Step 2 — publish the assets branch and enable Pages

```bash
git checkout --orphan ocr-assets
git rm -rf --quiet .
mkdir -p ocr && cp -r ocr-spike/staging/paddle ocr/
cp ocr-spike/staging/manifests/ipaste-ocr-windows-x64-*.json ocr/
printf 'iPaste OCR v2 assets. Do not edit.\n' > README.md
git add . && git commit -m "publish: paddle ocr v2 assets [skip ci]"
git push --force origin ocr-assets
# 然后在 Settings → Pages 把 source 设为 ocr-assets / (root)（工作流会用 API 自动做）
```

### Step 3 — GitHub Release (manifest fallback + archival copies)

GitHub asset names cannot contain `/`, so `paddle/{mode}/…` download paths are
not expressible there. The release therefore hosts (a) the two manifest JSONs
under their exact installer-fetched names — a working manifest fallback, whose
`baseUrl` still points at R2 for the model bytes — and (b) the six model files
under flattened prefixed names for archival:

```bash
DIST="$(mktemp -d)"
cp ocr-spike/staging/manifests/ipaste-ocr-windows-x64-fast.json "$DIST/"
cp ocr-spike/staging/manifests/ipaste-ocr-windows-x64-best.json "$DIST/"
cp ocr-spike/staging/paddle/fast/det.mnn          "$DIST/paddle-fast-det.mnn"
cp ocr-spike/staging/paddle/fast/rec.mnn          "$DIST/paddle-fast-rec.mnn"
cp ocr-spike/staging/paddle/fast/ppocr_keys_v5.txt "$DIST/paddle-fast-ppocr_keys_v5.txt"
cp ocr-spike/staging/paddle/best/det.mnn          "$DIST/paddle-best-det.mnn"
cp ocr-spike/staging/paddle/best/rec.mnn          "$DIST/paddle-best-rec.mnn"
cp ocr-spike/staging/paddle/best/ppocr_keys_v5.txt "$DIST/paddle-best-ppocr_keys_v5.txt"

gh release create ipaste-ocr-windows-v2 "$DIST"/* \
  --repo huangsheng6668/iPaste \
  --title "iPaste OCR engine assets v2 (paddle)" \
  --notes "PP-OCRv5 mobile MNN models (fast=fp16, best=fp32) + charset + installer v2 manifests. Source: rust-paddle-ocr @ 2d0a7e5, Apache-2.0; models: PaddleOCR, Apache-2.0. Manifest baseUrl points at R2; these model copies are archival."
```

### Step 4 — verify (read-only)

```bash
for mode in fast best; do
  echo "== $mode =="
  node -e '
    const m = require("./ocr-spike/staging/manifests/ipaste-ocr-windows-x64-" + process.argv[1] + ".json");
    for (const f of m.engine.files) console.log(m.engine.baseUrl + f.path + "  " + f.sha256);
  ' "$mode" | while read -r url expected; do
    actual="$(curl -fsSL "$url" | sha256sum | cut -d" " -f1)"
    [ "$actual" = "$expected" ] && echo "OK   $url" || echo "FAIL $url"
  done
  curl -fsSL "https://github.com/huangsheng6668/iPaste/releases/download/ipaste-ocr-windows-v2/ipaste-ocr-windows-x64-$mode.json" >/dev/null \
    && echo "OK   github $mode manifest" || echo "FAIL github $mode manifest"
done
```

### 4.1 未来升级到 Cloudflare R2（可选）

GitHub Pages 在中国大陆访问不稳定；若目标用户主要在大陆，建议后续升级
R2（免费层 10GB/月足够，但开通需绑卡）。做法：仓库配置五个 R2 secrets
（`R2_ACCOUNT_ID`/`R2_BUCKET`/`R2_ACCESS_KEY_ID`/`R2_SECRET_ACCESS_KEY`/
`IPASTE_OCR_R2_BASE_URL`，桶需公开读），然后用 R2 公开地址重跑 Step 1-2
（直传保留 `paddle/{mode}/` 键结构，命令见本仓库 git 历史中本文件的 R2
版本），并重传 Step 3 的 Release 清单。安装器无需改代码——manifest 的
`baseUrl` 即下载源。

## 5. Manga-OCR (mocr) model assets — ONNX edition

The standalone [`mocr_engine` process](../../apps/mocr-engine/src/main.rs)
runs ONNX inference without Python. The GPUI desktop app does not yet
download these models or dispatch recognition requests to this process.
Keep the published files available to existing clients.

Build the sidecar on Windows x64 or macOS Apple Silicon with
`cargo build --locked --release -p mocr-engine --features onnx --bin mocr_engine`.
Run the offline codec and model-switching tests with
`cargo test --locked -p mocr-engine`.

### Artifacts and provenance

Source model: <https://huggingface.co/kha-white/manga-ocr-base> (ViT encoder +
2-layer BERT char-level decoder, Apache-2.0), exported via
`export-mocr-onnx.py` (torch.onnx, opset 17, fp32, no kv-cache):

| Published as | Bytes (2026-08-21 export) | sha256 |
| --- | ---: | --- |
| `mocr/models/encoder.onnx` | 343,328,622 | `90b4298461cf4fe4ccb064bf6492df0c6ea9357e53883e076be1ff2fb7f83d3b` |
| `mocr/models/decoder.onnx` | 117,437,788 | `09acd70188d80887095bf116ea2859f58724d612ad6c614ef9d3d7b512b4c5f7` |
| `mocr/models/vocab.txt` | 24,072 | `344fbb6b8bf18c57839e924e2c9365434697e0227fac00b88bb4899b78aa594d` |

Export determinism is not byte-guaranteed across torch versions, so the
pipeline trusts the export's own `export-meta.json` (recomputed per export)
rather than the table above; the table is a reference for manual auditing.
Quality gate: `verify-mocr-onnx.py` — greedy ONNX output must equal the
official `model.generate` (beam=4) output on a synthetic Japanese-text image.

Decoder params pinned from the model config: start token 2 ([CLS]),
eos 3 ([SEP]), max_length 300; preprocessing 224² bilinear + mean/std 0.5.

### Size constraints and url overrides

encoder/decoder both exceed GitHub Pages' 100 MB per-file git-blob cap, so
the Pages branch carries only vocab.txt; the manifest's `--override-url`
pins both graphs to flattened Release assets under tag `ipaste-ocr-mocr-v1`
(Release assets allow up to 2 GB). The installer honors per-file absolute
`url` entries with the same public-host validation as `baseUrl`.

### Publish procedure

`publish-ocr-assets.yml` covers mocr end-to-end: Python/torch-cpu setup →
export from HF → sha-gated staging (via `--mocr-dir`) → manifest with both
override URLs → Pages sync (minus the two graphs) → the
`ipaste-ocr-mocr-v1` release → verification (vocab hashed, graphs
Content-Length checked). Manual local run:

```bash
python scripts/ocr-models/export-mocr-onnx.py \
  --src <manga_ocr weights dir or kha-white/manga-ocr-base> --out ocr-spike/mocr-onnx
python scripts/ocr-models/verify-mocr-onnx.py \
  --src <same> --onnx ocr-spike/mocr-onnx          # must print MATCH
node scripts/ocr-models/prepare-staging.mjs --mocr-dir ocr-spike/mocr-onnx
node scripts/ocr-models/build-manifest.mjs --dir ocr-spike/staging --engine mocr \
  --base-url "https://huangsheng6668.github.io/iPaste/ocr/" --engine-version 1.0.0 \
  --override-url "encoder.onnx=https://github.com/huangsheng6668/iPaste/releases/download/ipaste-ocr-mocr-v1/mocr-models-encoder.onnx" \
  --override-url "decoder.onnx=https://github.com/huangsheng6668/iPaste/releases/download/ipaste-ocr-mocr-v1/mocr-models-decoder.onnx" \
  --out ocr-spike/staging/manifests/ipaste-ocr-mocr-v1.json
```

Manifest fallback chain in the app mirrors paddle: R2 base URLs first
(when configured), then
`https://github.com/huangsheng6668/iPaste/releases/download/ipaste-ocr-mocr-v1/ipaste-ocr-mocr-v1.json`.

## 6. Conversion fallback (recorded, NOT used for this release)

If the pre-converted artifacts ever need regenerating from scratch: take the
official PP-OCRv5 mobile inference models from the PaddleOCR model zoo
(paddlepaddle.org.cn model list) and convert with rust-paddle-ocr's
`script/convert_paddle_to_mnn.py` (requires `pip install paddle2onnx mnn`).
Not exercised here — the repository's pre-converted files are pinned by
sha256 instead.
