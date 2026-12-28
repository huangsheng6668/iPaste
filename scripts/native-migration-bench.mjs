#!/usr/bin/env node
/**
 * iPaste GPUI 迁移合成数据、隔离 SQLite 查询和原生离屏绘制基准。
 *
 * 约束：
 * - 使用 Node 24 内置模块，离屏基准另外运行工作区已构建的 GPUI 预览程序；
 * - 严格拒绝写入或读取任何真实用户数据目录（%APPDATA%\com.ipaste.desktop 等）；
 * - 全部历史记录、分类条目、图片均为确定性合成数据，不接触真实剪贴板或系统凭据；
 * - 仅输出数量、路径、架构与延迟统计，不打印任何用户文本或密钥。
 *
 * 用法：
 *   node scripts/native-migration-bench.mjs --generate --size 5000 --out <isolated_dir> [--with-legacy-actions]
 *   node scripts/native-migration-bench.mjs --bench-offscreen [--release] [--reopen | --reopen-count N] [--reuse] [--sizes 5000,50000] [--warmup 1] [--iterations 20] [--json]
 *   node scripts/native-migration-bench.mjs --bench-sqlite [--sizes 1000,5000,50000] [--warmup 10] [--iterations 100] [--json]
 */

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { DatabaseSync } from "node:sqlite";
import { deflateSync } from "node:zlib";

function parseCount(flag, raw, minimum = 1) {
  const value = Number(raw);
  if (!/^\d+$/.test(raw) || !Number.isSafeInteger(value) || value < minimum) {
    throw new Error(`${flag} expects an integer >= ${minimum}, received ${raw}`);
  }
  return value;
}

function parseArgs(argv) {
  const opts = {
    mode: null,
    size: 5000,
    out: null,
    withLegacyActions: false,
    sizes: null,
    warmup: null,
    iterations: null,
    json: false,
    release: false,
    reopenCount: 0,
    reuse: false,
    interactions: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--generate") {
      opts.mode = "generate";
    } else if (arg === "--bench-offscreen") {
      opts.mode = "bench-offscreen";
    } else if (arg === "--bench-sqlite") {
      opts.mode = "bench-sqlite";
    } else if (arg === "--size") {
      opts.size = parseCount(arg, argv[++i]);
    } else if (arg === "--out") {
      opts.out = argv[++i];
    } else if (arg === "--with-legacy-actions") {
      opts.withLegacyActions = true;
    } else if (arg === "--sizes") {
      opts.sizes = (argv[++i] ?? "").split(",").map((s) => parseCount(arg, s.trim()));
    } else if (arg === "--warmup") {
      opts.warmup = parseCount(arg, argv[++i], 0);
    } else if (arg === "--iterations") {
      opts.iterations = parseCount(arg, argv[++i]);
    } else if (arg === "--release") {
      opts.release = true;
    } else if (arg === "--interactions") {
      opts.interactions = true;
    } else if (arg === "--reuse") {
      opts.reuse = true;
    } else if (arg === "--reopen" || arg === "--reopen-count") {
      if (opts.reopenCount) throw new Error("Specify the reopen count only once");
      opts.reopenCount = arg === "--reopen" ? 1 : parseCount(arg, argv[++i]);
      if (opts.reopenCount > 2000) throw new Error("--reopen-count must not exceed 2000");
    } else if (arg === "--json") {
      opts.json = true;
    } else if (arg === "--help" || arg === "-h") {
      printUsage();
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  const offscreen = opts.mode === "bench-offscreen";
  if (opts.reuse && !opts.reopenCount) throw new Error("--reuse requires --reopen or --reopen-count");
  if (!offscreen && (opts.release || opts.reopenCount)) {
    throw new Error("--release, --reopen and --reopen-count require --bench-offscreen");
  }
  if (opts.interactions && (!offscreen || opts.reopenCount || opts.warmup !== null || opts.iterations !== null)) {
    throw new Error("--interactions requires --bench-offscreen, fixed 10 warmups / 100 samples and no --reopen");
  }
  if (opts.interactions && opts.sizes?.some((size) => size < 5000)) {
    throw new Error("--interactions needs at least 5000 synthetic rows");
  }
  opts.sizes ??= offscreen ? [5000, 50000] : [1000, 5000, 50000];
  // Each repeated-open sample is one process, including its initial frame.
  opts.warmup ??= opts.reopenCount > 1 ? 0 : offscreen ? 1 : 10;
  opts.iterations ??= opts.reopenCount > 1 ? 1 : offscreen ? 20 : 100;
  return opts;
}

function printUsage() {
  console.log(
    [
      "Usage:",
      "  node scripts/native-migration-bench.mjs --generate --size <N> --out <dir> [--with-legacy-actions]",
      "  node scripts/native-migration-bench.mjs --bench-offscreen [--release] [--reopen | --reopen-count N] [--reuse] [--sizes 5000,50000] [--warmup 1] [--iterations 20] [--json]",
      "  node scripts/native-migration-bench.mjs --bench-offscreen --interactions [--release] [--sizes 5000,50000] [--json]",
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

function generateFixture({ size, outDir, withLegacyActions, baseEpochMs = Date.UTC(2026, 11, 19, 12) }) {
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
  // 对齐 crates/ipaste-core/src/store.rs 的核心查询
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

const framePhases = [
  "context_ms", "gpui_init_ms", "window_ms", "snapshot_wait_ms", "prepare_ms", "draw_ms",
];
// The request runs during window creation. Only the wait after creation is additive.
const frameMetrics = ["elapsed_ms", ...framePhases, "snapshot_ms"];

function measureFrames(binary, { layout, outDir, size }, reopenCount, reuse) {
  const flags = reopenCount > 1 ? ["--reopen-count", String(reopenCount)] : reopenCount ? ["--reopen"] : [];
  if (reuse) flags.push("--reuse");
  const run = spawnSync(
    binary,
    ["--bench-offscreen", ...flags, "--layout", layout, "--data-dir", outDir],
    { windowsHide: true, timeout: 20000 + reopenCount * 1000, maxBuffer: 4 * 1024 * 1024, encoding: "utf8" },
  );
  if (run.error) throw run.error;
  if (run.status !== 0) {
    throw new Error(`Preview failed (${size}, ${layout}, exit ${run.status})`);
  }
  const lines = run.stdout.trim().split(/\r?\n/);
  if (lines.length !== reopenCount + 1) {
    throw new Error(`Expected ${reopenCount + 1} frame(s) for ${size} ${layout}, got ${lines.length}`);
  }
  return lines.map((line, i) => validateFrame(JSON.parse(line), size, layout, i > 0, i > 0 && reuse));
}

function processTrend({ size, layout }, iteration, frames) {
  const fields = ["private_bytes", "working_set_bytes", "handles", "gdi_objects", "user_objects"];
  const peak = Object.fromEntries(fields.map((key) => [key, 0]));
  const checkpoints = [];
  const step = Math.ceil(frames.length / 10);
  for (const [i, frame] of frames.entries()) {
    for (const key of fields) {
      const value = frame.process?.[key];
      if (!Number.isSafeInteger(value) || value <= 0) {
        throw new Error(`Missing Windows ${key} for ${size} ${layout}, reopen ${i + 1}`);
      }
      peak[key] = Math.max(peak[key], value);
    }
    if (!i || (i + 1) % step === 0 || i + 1 === frames.length) {
      checkpoints.push({ reopen: i + 1, ...frame.process });
    }
  }
  return { size, layout, iteration, peak, checkpoints };
}

function validateFrame(sample, size, layout, reopened, reused) {
  if (
    sample.reused !== reused ||
    sample.event !== (reopened ? "offscreen_reopen" : "offscreen_frame") ||
    (reopened && (sample.context_ms !== 0 || sample.gpui_init_ms !== 0)) ||
    typeof sample.first_draw !== "boolean" ||
    sample.snapshot_ms < sample.snapshot_wait_ms ||
    sample.snapshot_ms > sample.window_ms + sample.snapshot_wait_ms + 0.02 ||
    sample.total_clips !== size ||
    sample.clips_loaded !== Math.min(20, size) ||
    frameMetrics.some((key) => !Number.isFinite(sample[key]) || sample[key] < 0) ||
    // Each timer is rounded to 0.01 ms, including the overall time.
    Math.abs(framePhases.reduce((sum, key) => sum + sample[key], 0) - sample.elapsed_ms) > 0.04
  ) {
    throw new Error(`Unexpected preview result (${size}, ${layout})`);
  }
  return sample;
}

function measureInteractions(binary, { size, layout, outDir }) {
  const run = spawnSync(
    binary,
    ["--bench-offscreen", "--interactions", "--layout", layout, "--data-dir", outDir],
    { windowsHide: true, timeout: 100000, encoding: "utf8" },
  );
  if (run.error) throw run.error;
  if (run.status !== 0) throw new Error(`Interaction probe failed (${size}, ${layout}, exit ${run.status})`);
  const data = JSON.parse(run.stdout);
  if (data.event !== "panel_interactions" || data.total_clips !== size || data.samples !== 100) {
    throw new Error("Unexpected interaction sample count or fixture");
  }
  return ["result", "result_drawn", "scroll"].map((metric) => {
    const { p50_ms, p95_ms } = data[metric];
    if (!Number.isFinite(p50_ms) || !Number.isFinite(p95_ms) || p50_ms < 0 || p95_ms < p50_ms) {
      throw new Error(`Invalid ${metric} measurement`);
    }
    return { size, layout, metric, p50_ms, p95_ms };
  });
}

function runBenchOffscreen({ sizes, warmup, iterations, json, release, reopenCount, reuse, interactions }) {
  const exe = process.platform === "win32" ? "ipaste-gpui.exe" : "ipaste-gpui";
  const build = release ? "release" : "debug";
  const binary = path.resolve(import.meta.dirname, "..", "target", build, exe);
  const tmp = assertSafeIsolatedDir(os.tmpdir());
  const root = mkdtempSync(path.join(tmp, "ipaste-gpui-frames-"));
  const results = [];
  const slowestFrames = [];
  const firstDraws = [];
  const processTrends = [];
  try {
    // 使用相对当前时间的合成数据，以免启动清理误删超过保留天数的夹具。
    const baseEpochMs = Date.now();
    const cases = [...new Set(sizes)].flatMap((size) => {
      const outDir = path.join(root, String(size));
      generateFixture({ size, outDir, withLegacyActions: false, baseEpochMs });
      return ["top", "side"].map((layout) => ({
        size, layout, outDir, first: [], reopened: [],
      }));
    });
    if (interactions) {
      const samples = cases.flatMap((item) => measureInteractions(binary, item));
      if (json) console.log(JSON.stringify({ build, warmup: 10, iterations: 100, results: samples }, null, 2));
      else console.table(samples);
      return;
    }
    for (let round = 0; round < warmup + iterations; round++) {
      for (const testCase of cases) {
        const [first, ...reopened] = measureFrames(binary, testCase, reopenCount, reuse);
        if (round < warmup) continue;
        testCase.first.push(first);
        testCase.reopened.push(...reopened);
        if (reopenCount > 1 && process.platform === "win32") {
          processTrends.push(processTrend(testCase, round - warmup + 1, reopened));
        }
      }
    }
    for (const { size, layout, first, reopened } of cases) {
      for (const samples of [first, reopened]) {
        if (!samples.length) continue;
        // 分段最大值可能来自不同进程，保留总耗时最长的那次完整计时。
        firstDraws.push({
          size, layout, event: samples[0].event,
          ready: samples.filter((s) => s.first_draw).length, samples: samples.length,
        });
        const slowest = samples.reduce((a, b) => a.elapsed_ms >= b.elapsed_ms ? a : b);
        slowestFrames.push({ size, layout, iteration: samples.indexOf(slowest) + 1, ...slowest });
        for (const metric of frameMetrics) {
          results.push({ size, layout, event: slowest.event, metric, ...summarize(samples.map((s) => s[metric])) });
        }
      }
    }
  } finally {
    if (path.dirname(root) === tmp && path.basename(root).startsWith("ipaste-gpui-frames-")) {
      rmSync(root, { recursive: true, force: true, maxRetries: 3 });
    }
  }
  if (json) {
    console.log(JSON.stringify({
      build, reopen: reopenCount > 0, reopenCount, reuse, warmup, iterations, results, firstDraws, slowestFrames, processTrends,
    }, null, 2));
  } else {
    console.table(results);
    console.log("Initial snapshots ready for the first draw");
    console.table(firstDraws);
    console.log("Slowest frame per size and layout (ms)");
    console.table(slowestFrames);
    for (const { size, layout, iteration, checkpoints, peak } of processTrends) {
      console.log(`Process resources at reopen (${size} ${layout}, run ${iteration})`);
      console.table([...checkpoints, { reopen: "peak", ...peak }]);
    }
  }
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.mode === "generate") {
    if (!opts.out) {
      throw new Error("--generate requires --out <dir>");
    }
    const meta = generateFixture({
      size: opts.size,
      outDir: opts.out,
      withLegacyActions: opts.withLegacyActions,
    });
    console.log(JSON.stringify(meta, null, 2));
  } else if (opts.mode === "bench-offscreen") {
    runBenchOffscreen(opts);
  } else if (opts.mode === "bench-sqlite") {
    runBenchSqlite(opts);
  } else {
    printUsage();
    process.exit(1);
  }
}

main();
