#!/usr/bin/env node
/**
 * iPaste GPUI 迁移合成 1k/5k/50k 数据夹具与隔离 SQLite 基准脚本（Task 0.1 / 0.2）。
 *
 * 约束：
 * - 仅使用 Node 24 内置模块（node:sqlite / node:crypto / node:fs / node:os / node:path / node:perf_hooks / node:zlib）；
 * - 严格拒绝写入或读取任何真实用户数据目录（%APPDATA%\com.ipaste.desktop 等）；
 * - 全部历史记录、分类条目、图片均为确定性合成数据，不接触真实剪贴板或系统凭据；
 * - 仅输出数量、路径、架构与延迟统计，不打印任何用户文本或密钥。
 *
 * 用法：
 *   node scripts/native-migration-bench.mjs --generate --size 5000 --out <isolated_dir> [--with-legacy-actions]
 *   node scripts/native-migration-bench.mjs --bench-sqlite [--sizes 1000,5000,50000] [--warmup 10] [--iterations 100] [--json]
 */

import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { DatabaseSync } from "node:sqlite";
import { deflateSync } from "node:zlib";

function parseArgs(argv) {
  const opts = {
    mode: null,
    size: 5000,
    out: null,
    withLegacyActions: false,
    sizes: [1000, 5000, 50000],
    warmup: 10,
    iterations: 100,
    json: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--generate") {
      opts.mode = "generate";
    } else if (arg === "--bench-sqlite") {
      opts.mode = "bench-sqlite";
    } else if (arg === "--size") {
      opts.size = Number.parseInt(argv[++i], 10);
    } else if (arg === "--out") {
      opts.out = argv[++i];
    } else if (arg === "--with-legacy-actions") {
      opts.withLegacyActions = true;
    } else if (arg === "--sizes") {
      opts.sizes = argv[++i]
        .split(",")
        .map((s) => Number.parseInt(s.trim(), 10))
        .filter((n) => Number.isFinite(n) && n > 0);
    } else if (arg === "--warmup") {
      opts.warmup = Number.parseInt(argv[++i], 10);
    } else if (arg === "--iterations") {
      opts.iterations = Number.parseInt(argv[++i], 10);
    } else if (arg === "--json") {
      opts.json = true;
    } else if (arg === "--help" || arg === "-h") {
      printUsage();
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return opts;
}

function printUsage() {
  console.log(
    [
      "Usage:",
      "  node scripts/native-migration-bench.mjs --generate --size <N> --out <dir> [--with-legacy-actions]",
      "  node scripts/native-migration-bench.mjs --bench-sqlite [--sizes 1000,5000,50000] [--warmup 10] [--iterations 100] [--json]",
    ].join("\n"),
  );
}

/**
 * 安全护栏：拒绝目标目录指向或落入任何已知真实 iPaste 用户数据目录。
 */
function assertSafeIsolatedDir(targetDir) {
  const resolved = path.resolve(targetDir);
  const norm = resolved.toLowerCase();
  const forbidden = [];

  if (process.env.APPDATA) {
    forbidden.push(path.resolve(process.env.APPDATA, "com.ipaste.desktop"));
  }
  if (process.env.LOCALAPPDATA) {
    forbidden.push(path.resolve(process.env.LOCALAPPDATA, "com.ipaste.desktop"));
  }
  const home = os.homedir();
  if (home) {
    forbidden.push(path.resolve(home, "Library", "Application Support", "com.ipaste.desktop"));
    forbidden.push(path.resolve(home, ".local", "share", "com.ipaste.desktop"));
    forbidden.push(path.resolve(home, ".config", "com.ipaste.desktop"));
  }

  for (const base of forbidden) {
    const baseNorm = base.toLowerCase();
    if (norm === baseNorm || norm.startsWith(baseNorm + path.sep)) {
      throw new Error(
        `Refusing to write inside real iPaste user data root: ${resolved}`,
      );
    }
  }
  return resolved;
}

function sha256Hex(text) {
  return createHash("sha256").update(text).digest("hex");
}

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c ^= buf[i];
    for (let k = 0; k < 8; k += 1) {
      c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const typeBuf = Buffer.from(type, "ascii");
  const lenBuf = Buffer.alloc(4);
  lenBuf.writeUInt32BE(data.length, 0);
  const crcInput = Buffer.concat([typeBuf, data]);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(crcInput), 0);
  return Buffer.concat([lenBuf, typeBuf, data, crcBuf]);
}

/**
 * 生成确定性 64x64 合成 RGBA PNG（无外部依赖）。
 */
function makeSyntheticPng(seedIndex) {
  const width = 64;
  const height = 64;
  const raw = Buffer.alloc(height * (1 + width * 4));
  const baseR = (seedIndex * 37) & 0xff;
  const baseG = (seedIndex * 73) & 0xff;
  const baseB = (seedIndex * 131) & 0xff;

  for (let y = 0; y < height; y += 1) {
    const rowStart = y * (1 + width * 4);
    raw[rowStart] = 0; // filter None
    for (let x = 0; x < width; x += 1) {
      const px = rowStart + 1 + x * 4;
      raw[px] = (baseR + x * 3) & 0xff;
      raw[px + 1] = (baseG + y * 3) & 0xff;
      raw[px + 2] = baseB;
      raw[px + 3] = 255;
    }
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const idat = deflateSync(raw);
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  return Buffer.concat([
    signature,
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", idat),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function createSchema(db, withLegacyActions) {
  db.exec(`
    PRAGMA journal_mode = WAL;
    PRAGMA synchronous = NORMAL;
    PRAGMA foreign_keys = ON;

    CREATE TABLE IF NOT EXISTS clips (
      id TEXT PRIMARY KEY,
      clip_type TEXT NOT NULL,
      content_hash TEXT NOT NULL UNIQUE,
      display_name TEXT,
      preview_text TEXT NOT NULL,
      text TEXT NOT NULL,
      source_app TEXT,
      last_captured_at TEXT NOT NULL,
      favorite_count INTEGER NOT NULL DEFAULT 0,
      is_pinned INTEGER NOT NULL DEFAULT 0
    );

    CREATE INDEX IF NOT EXISTS idx_clips_last_captured_at_dt
      ON clips(datetime(last_captured_at) DESC);

    CREATE TABLE IF NOT EXISTS categories (
      id TEXT PRIMARY KEY,
      name TEXT NOT NULL,
      color TEXT NOT NULL,
      sort_order INTEGER NOT NULL,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS category_items (
      id TEXT PRIMARY KEY,
      category_id TEXT NOT NULL,
      clip_snapshot_id TEXT NOT NULL,
      clip_type TEXT NOT NULL,
      content_hash TEXT NOT NULL,
      display_name TEXT,
      preview_text TEXT NOT NULL,
      text TEXT NOT NULL,
      sort_order INTEGER NOT NULL,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      sync_state TEXT NOT NULL DEFAULT 'local',
      is_pinned INTEGER NOT NULL DEFAULT 0,
      FOREIGN KEY(category_id) REFERENCES categories(id) ON DELETE CASCADE
    );

    CREATE UNIQUE INDEX IF NOT EXISTS idx_category_items_unique_clip
      ON category_items(category_id, content_hash);
    CREATE INDEX IF NOT EXISTS idx_category_items_category
      ON category_items(category_id, sort_order);

    CREATE TABLE IF NOT EXISTS settings (
      key TEXT PRIMARY KEY,
      value TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS paired_devices (
      node_id TEXT PRIMARY KEY,
      device_name TEXT NOT NULL,
      relay_url TEXT,
      direct_addrs TEXT NOT NULL DEFAULT '[]',
      auto_sync_mode TEXT NOT NULL DEFAULT 'text_only',
      recv_auto_sync_mode TEXT NOT NULL DEFAULT 'text_only',
      added_at TEXT NOT NULL,
      last_seen_at TEXT,
      revoked_at TEXT
    );

    CREATE TABLE IF NOT EXISTS sync_tombstones (
      entity TEXT NOT NULL,
      entity_id TEXT NOT NULL,
      created_at TEXT NOT NULL,
      PRIMARY KEY(entity, entity_id)
    );

    CREATE VIRTUAL TABLE IF NOT EXISTS clips_fts USING fts5(
      display_name, preview_text, text,
      content='clips', content_rowid='rowid',
      tokenize='trigram'
    );

    CREATE TRIGGER IF NOT EXISTS clips_fts_ai AFTER INSERT ON clips BEGIN
      INSERT INTO clips_fts(rowid, display_name, preview_text, text)
      VALUES (new.rowid, COALESCE(new.display_name, ''), new.preview_text,
              CASE WHEN new.clip_type != 'image' THEN new.text ELSE '' END);
    END;

    CREATE TRIGGER IF NOT EXISTS clips_fts_ad AFTER DELETE ON clips BEGIN
      INSERT INTO clips_fts(clips_fts, rowid, display_name, preview_text, text)
      VALUES ('delete', old.rowid, COALESCE(old.display_name, ''), old.preview_text,
              CASE WHEN old.clip_type != 'image' THEN old.text ELSE '' END);
    END;

    CREATE TRIGGER IF NOT EXISTS clips_fts_au
    AFTER UPDATE OF display_name, preview_text, text, clip_type ON clips BEGIN
      INSERT INTO clips_fts(clips_fts, rowid, display_name, preview_text, text)
      VALUES ('delete', old.rowid, COALESCE(old.display_name, ''), old.preview_text,
              CASE WHEN old.clip_type != 'image' THEN old.text ELSE '' END);
      INSERT INTO clips_fts(rowid, display_name, preview_text, text)
      VALUES (new.rowid, COALESCE(new.display_name, ''), new.preview_text,
              CASE WHEN new.clip_type != 'image' THEN new.text ELSE '' END);
    END;
  `);

  if (withLegacyActions) {
    db.exec(`
      CREATE TABLE IF NOT EXISTS automations (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        command TEXT NOT NULL,
        working_dir TEXT,
        require_confirm INTEGER NOT NULL DEFAULT 1,
        confirmed_command_hash TEXT,
        sort_order INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );
      CREATE TABLE IF NOT EXISTS automation_runs (
        id TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL,
        status TEXT NOT NULL,
        exit_code INTEGER,
        stdout TEXT NOT NULL DEFAULT '',
        stderr TEXT NOT NULL DEFAULT '',
        started_at TEXT NOT NULL,
        finished_at TEXT
      );
    `);
  }
}

function isoSecondsFromBase(baseEpochMs, offsetSeconds) {
  return new Date(baseEpochMs - offsetSeconds * 1000).toISOString().replace(/\.\d{3}Z$/, "Z");
}

function generateFixture({ size, outDir, withLegacyActions }) {
  const safeDir = assertSafeIsolatedDir(outDir);
  const imageDir = path.join(safeDir, "clip-images");
  mkdirSync(imageDir, { recursive: true });

  const dbPath = path.join(safeDir, "ipaste.sqlite3");
  rmSync(dbPath, { force: true });
  rmSync(`${dbPath}-wal`, { force: true });
  rmSync(`${dbPath}-shm`, { force: true });

  const db = new DatabaseSync(dbPath);
  try {
    createSchema(db, withLegacyActions);

    const baseEpochMs = Date.UTC(2026, 11, 19, 12, 0, 0);
    const longFiller = "synthetic_long_payload_segment_0123456789abcdef_".repeat(170); // ~8KB

    const insertClip = db.prepare(`
      INSERT INTO clips (
        id, clip_type, content_hash, display_name, preview_text, text,
        source_app, last_captured_at, favorite_count, is_pinned
      ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    `);

    const insertCat = db.prepare(`
      INSERT INTO categories (id, name, color, sort_order, created_at, updated_at)
      VALUES (?, ?, ?, ?, ?, ?)
    `);

    const insertCatItem = db.prepare(`
      INSERT INTO category_items (
        id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
        preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
      ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'local', 0)
    `);

    const insertSetting = db.prepare(`
      INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)
    `);

    // 预生成 10 张确定性合成 PNG 复用，避免 50k 夹具写出上千个冗余文件，同时每条图片行指向真实存在的隔离图片文件
    const pngPaths = [];
    for (let k = 0; k < 10; k += 1) {
      const pngBytes = makeSyntheticPng(k);
      const imgHash = createHash("sha256").update(pngBytes).digest("hex");
      const filePath = path.join(imageDir, `${imgHash}.png`);
      writeFileSync(filePath, pngBytes);
      pngPaths.push(filePath);
    }

    const counts = { text: 0, link: 0, color: 0, image: 0, longText: 0 };

    db.exec("BEGIN");
    for (let i = 0; i < size; i += 1) {
      const bucket = i % 20; // 0..15 text(80%), 16..17 link(10%), 18 color(5%), 19 image(5%)
      const ts = isoSecondsFromBase(baseEpochMs, i * 15);
      const id = `syn-clip-${String(i).padStart(6, "0")}`;
      let clipType = "text";
      let displayName = null;
      let text = "";
      let previewText = "";

      if (bucket <= 15) {
        counts.text += 1;
        if (i % 20 === 0) {
          counts.longText += 1;
          text = `synthetic_hit long doc #${i} 剪贴板性能基准测试 ${longFiller}`;
          previewText = text.slice(0, 140);
          displayName = i % 100 === 0 ? `Synthetic Doc ${i}` : null;
        } else if (i % 4 === 1) {
          text = `剪贴板合成记录 ${i} — native gpui search benchmark token_${i % 97}`;
          previewText = text;
        } else if (i % 4 === 2) {
          text = `fn snippet_${i}(x: usize) -> usize { x.saturating_add(${i % 31}) }`;
          previewText = text;
        } else {
          text = `synthetic_hit item #${i} clipboard manager latency probe group_${i % 50}`;
          previewText = text;
        }
      } else if (bucket <= 17) {
        clipType = "link";
        counts.link += 1;
        text = `https://example.invalid/docs/clip-${i}?ref=synthetic_hit`;
        previewText = text;
      } else if (bucket === 18) {
        clipType = "color";
        counts.color += 1;
        const hex = ((0x0f766e + i * 7919) & 0xffffff).toString(16).padStart(6, "0");
        text = `#${hex}`;
        previewText = text;
      } else {
        clipType = "image";
        counts.image += 1;
        const imgPath = pngPaths[i % pngPaths.length];
        text = imgPath;
        previewText = `Synthetic Image 64x64 #${i}`;
      }

      const contentHash = sha256Hex(`${clipType}:${i}:${text}`);
      insertClip.run(
        id,
        clipType,
        contentHash,
        displayName,
        previewText,
        text,
        "synthetic-bench",
        ts,
        0,
        i < 3 ? 1 : 0,
      );
    }

    const categories = [
      { id: "cat-syn-0", name: "Templates", color: "#0f766e" },
      { id: "cat-syn-1", name: "Snippets", color: "#2563eb" },
      { id: "cat-syn-2", name: "Links", color: "#7c3aed" },
      { id: "cat-syn-3", name: "Notes", color: "#d97706" },
      { id: "cat-syn-4", name: "Archive", color: "#475569" },
    ];
    const nowIso = isoSecondsFromBase(baseEpochMs, 0);
    for (let c = 0; c < categories.length; c += 1) {
      const cat = categories[c];
      insertCat.run(cat.id, cat.name, cat.color, c, nowIso, nowIso);
      for (let j = 0; j < 20; j += 1) {
        const itemId = `cat-item-${c}-${j}`;
        const itemText = `catfallback-alpha-${c}-${j} saved category snapshot #${c * 20 + j}`;
        insertCatItem.run(
          itemId,
          cat.id,
          itemId,
          "text",
          sha256Hex(itemText),
          j === 0 ? `Fallback Marker ${c}` : null,
          itemText,
          itemText,
          j,
          nowIso,
          nowIso,
        );
      }
    }

    insertSetting.run("migrated_clips_fts", "1");
    insertSetting.run("_recv_gate_materialized", "1");
    insertSetting.run("sync_auto_push_master", "false");
    insertSetting.run("retention_days", "30");

    if (withLegacyActions) {
      db.prepare(
        `INSERT INTO automations (id, name, command, working_dir, require_confirm, confirmed_command_hash, sort_order, created_at, updated_at)
         VALUES ('legacy-act-1', 'Legacy Synthetic Echo', 'echo synthetic', NULL, 1, 'deadbeef', 0, ?, ?)`,
      ).run(nowIso, nowIso);
      db.prepare(
        `INSERT INTO automation_runs (id, automation_id, status, exit_code, stdout, stderr, started_at, finished_at)
         VALUES ('legacy-run-1', 'legacy-act-1', 'running', NULL, 'synthetic stdout', '', ?, NULL)`,
      ).run(nowIso);
    }
    db.exec("COMMIT");
    db.exec("PRAGMA wal_checkpoint(TRUNCATE);");

    const meta = {
      outDir: safeDir,
      dbPath,
      imageDir,
      size,
      counts,
      categories: categories.length,
      categoryItems: categories.length * 20,
      withLegacyActions,
    };
    return {
      ...meta,
      metadataSha256: sha256Hex(JSON.stringify(meta)),
    };
  } finally {
    db.close();
  }
}

function percentile(sorted, p) {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1);
  return sorted[Math.max(0, idx)];
}

function summarize(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const sum = sorted.reduce((acc, v) => acc + v, 0);
  return {
    samples: sorted.length,
    p50_ms: Number(percentile(sorted, 50).toFixed(3)),
    p95_ms: Number(percentile(sorted, 95).toFixed(3)),
    mean_ms: Number((sum / sorted.length).toFixed(3)),
    max_ms: Number((sorted[sorted.length - 1] ?? 0).toFixed(3)),
  };
}

function benchQueriesOnDb(db, warmup, iterations) {
  // 对齐 src-tauri/src/store/clips.rs 的核心查询
  const stmtEmptyCounts = db.prepare(`
    SELECT COALESCE(SUM(1), 0) AS total,
           COALESCE(SUM(CASE WHEN clip_type != 'image' THEN 1 ELSE 0 END), 0) AS text_cnt,
           COALESCE(SUM(CASE WHEN clip_type = 'image' THEN 1 ELSE 0 END), 0) AS img_cnt
    FROM clips
  `);
  const stmtAllCount = db.prepare("SELECT COUNT(*) AS cnt FROM clips");
  const stmtFirstPage = db.prepare(`
    SELECT id, clip_type, content_hash, display_name, preview_text, text,
           source_app, last_captured_at, favorite_count, is_pinned
    FROM clips
    ORDER BY last_captured_at DESC
    LIMIT 21 OFFSET 0
  `);

  const stmtFtsCounts = db.prepare(`
    SELECT COALESCE(SUM(1), 0) AS total,
           COALESCE(SUM(CASE WHEN clip_type != 'image' THEN 1 ELSE 0 END), 0) AS text_cnt,
           COALESCE(SUM(CASE WHEN clip_type = 'image' THEN 1 ELSE 0 END), 0) AS img_cnt
    FROM clips
    WHERE (clips.rowid IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?)
       OR lower(clip_type) LIKE ?
       OR (clip_type = 'image' AND '图片 image' LIKE ?))
  `);
  const stmtFtsPage = db.prepare(`
    SELECT id, clip_type, content_hash, display_name, preview_text, text,
           source_app, last_captured_at, favorite_count, is_pinned
    FROM clips
    WHERE (clips.rowid IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?)
       OR lower(clip_type) LIKE ?
       OR (clip_type = 'image' AND '图片 image' LIKE ?))
    ORDER BY last_captured_at DESC
    LIMIT 21 OFFSET 0
  `);

  const stmtShortLikeCounts = db.prepare(`
    SELECT COALESCE(SUM(1), 0) AS total,
           COALESCE(SUM(CASE WHEN clip_type != 'image' THEN 1 ELSE 0 END), 0) AS text_cnt,
           COALESCE(SUM(CASE WHEN clip_type = 'image' THEN 1 ELSE 0 END), 0) AS img_cnt
    FROM clips
    WHERE (lower(COALESCE(display_name, '')) LIKE ?
       OR lower(preview_text) LIKE ?
       OR lower(clip_type) LIKE ?
       OR (clip_type != 'image' AND lower(text) LIKE ?)
       OR (clip_type = 'image' AND '图片 image' LIKE ?))
  `);
  const stmtShortLikePage = db.prepare(`
    SELECT id, clip_type, content_hash, display_name, preview_text, text,
           source_app, last_captured_at, favorite_count, is_pinned
    FROM clips
    WHERE (lower(COALESCE(display_name, '')) LIKE ?
       OR lower(preview_text) LIKE ?
       OR lower(clip_type) LIKE ?
       OR (clip_type != 'image' AND lower(text) LIKE ?)
       OR (clip_type = 'image' AND '图片 image' LIKE ?))
    ORDER BY last_captured_at DESC
    LIMIT 21 OFFSET 0
  `);

  const stmtCategoryFallback = db.prepare(`
    SELECT id, category_id, clip_type, display_name, preview_text, text, sort_order
    FROM category_items
    WHERE (lower(COALESCE(display_name, '')) LIKE ?
       OR lower(preview_text) LIKE ?
       OR lower(clip_type) LIKE ?
       OR (clip_type != 'image' AND lower(text) LIKE ?))
    ORDER BY category_id, sort_order
  `);

  const cases = [
    {
      name: "first_page_20",
      run() {
        const c = stmtEmptyCounts.get();
        const all = stmtAllCount.get();
        const rows = stmtFirstPage.all();
        if (rows.length === 0 || all.cnt !== c.total) {
          throw new Error("first_page_20 invariant failed");
        }
      },
    },
    {
      name: "search_fts_hit",
      run() {
        const phrase = '"synthetic_hit"';
        const pat = "%synthetic_hit%";
        const c = stmtFtsCounts.get(phrase, pat, pat);
        const rows = stmtFtsPage.all(phrase, pat, pat);
        if (c.total === 0 || rows.length === 0) {
          throw new Error("search_fts_hit expected matches");
        }
      },
    },
    {
      name: "search_short_like",
      run() {
        const pat = "%剪贴%";
        const c = stmtShortLikeCounts.get(pat, pat, pat, pat, pat);
        const rows = stmtShortLikePage.all(pat, pat, pat, pat, pat);
        if (c.total === 0 || rows.length === 0) {
          throw new Error("search_short_like expected matches");
        }
      },
    },
    {
      name: "search_no_match_category_fallback",
      run() {
        const phrase = '"catfallback-alpha-0-0"';
        const pat = "%catfallback-alpha-0-0%";
        const c = stmtFtsCounts.get(phrase, pat, pat);
        if (c.total !== 0) {
          throw new Error("expected 0 history hits for category fallback query");
        }
        const catRows = stmtCategoryFallback.all(pat, pat, pat, pat);
        if (catRows.length === 0) {
          throw new Error("expected category fallback hit");
        }
      },
    },
  ];

  const results = {};
  for (const testCase of cases) {
    for (let w = 0; w < warmup; w += 1) {
      testCase.run();
    }
    const samples = [];
    let failures = 0;
    for (let it = 0; it < iterations; it += 1) {
      const t0 = performance.now();
      try {
        testCase.run();
      } catch {
        failures += 1;
      }
      samples.push(performance.now() - t0);
    }
    results[testCase.name] = {
      ...summarize(samples),
      failures,
    };
  }
  return results;
}

function runBenchSqlite({ sizes, warmup, iterations, json }) {
  const tempRoot = mkdtempSync(path.join(os.tmpdir(), "ipaste-gpui-bench-"));
  const report = {
    host: {
      platform: process.platform,
      arch: process.arch,
      node: process.version,
      cpus: os.cpus().length,
      totalMemGiB: Number((os.totalmem() / 1024 ** 3).toFixed(1)),
    },
    warmup,
    iterations,
    results: {},
  };

  try {
    for (const size of sizes) {
      const subDir = path.join(tempRoot, `fixture-${size}`);
      const genStart = performance.now();
      const meta = generateFixture({ size, outDir: subDir, withLegacyActions: false });
      const genMs = Number((performance.now() - genStart).toFixed(1));

      const db = new DatabaseSync(meta.dbPath, { readOnly: true });
      try {
        const queries = benchQueriesOnDb(db, warmup, iterations);
        report.results[String(size)] = {
          generate_ms: genMs,
          counts: meta.counts,
          queries,
        };
      } finally {
        db.close();
      }
    }
  } finally {
    rmSync(tempRoot, { recursive: true, force: true });
  }

  if (json) {
    console.log(JSON.stringify(report, null, 2));
  } else {
    console.log(
      `Isolated SQLite benchmark (warmup=${warmup}, iterations=${iterations}, node=${report.host.node})`,
    );
    for (const size of sizes) {
      const entry = report.results[String(size)];
      console.log(`\n### ${size} synthetic clips (generated in ${entry.generate_ms} ms)`);
      console.log("| Query | p50 (ms) | p95 (ms) | mean (ms) | max (ms) | failures |");
      console.log("|---|---:|---:|---:|---:|---:|");
      for (const [qName, stats] of Object.entries(entry.queries)) {
        console.log(
          `| ${qName} | ${stats.p50_ms} | ${stats.p95_ms} | ${stats.mean_ms} | ${stats.max_ms} | ${stats.failures} |`,
        );
      }
    }
  }
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.mode === "generate") {
    if (!opts.out) {
      throw new Error("--generate requires --out <dir>");
    }
    if (!Number.isFinite(opts.size) || opts.size <= 0) {
      throw new Error("--size must be a positive integer");
    }
    const meta = generateFixture({
      size: opts.size,
      outDir: opts.out,
      withLegacyActions: opts.withLegacyActions,
    });
    console.log(JSON.stringify(meta, null, 2));
  } else if (opts.mode === "bench-sqlite") {
    runBenchSqlite(opts);
  } else {
    printUsage();
    process.exit(1);
  }
}

main();
