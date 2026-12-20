import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import path from "node:path";

/**
 * 显式隔离旧 Tauri 通道与原生 GPUI 通道，禁止共享未类型化的 `latest.json` 常量。
 * - `legacy-tauri`：维持既有 v1.12.x 已安装用户的更新契约（latest.json + version: trusted comment）。
 * - `native-gpui-preview`：隔离预览通道，永不覆盖 latest.json，永不标记 GitHub releases/latest。
 * - `native-gpui`：原生 GPUI 正式通道（独立 native/latest.json 路径，仅 Gate 3 显式授权后启用）。
 */

export const LEGACY_TAURI_CHANNEL = Object.freeze({
  id: "legacy-tauri",
  isNativeGpui: false,
  manifestFileName: "latest.json",
  manifestRelPath: "latest.json",
  tagPrefix: "iPaste-v",
  markGithubLatest: true,
  prerelease: false,
  targetsForVersion(version) {
    return [
      ["darwin-aarch64", "iPaste_aarch64.app.tar.gz"],
      ["darwin-aarch64-app", "iPaste_aarch64.app.tar.gz"],
      ["darwin-x86_64", "iPaste_x64.app.tar.gz"],
      ["darwin-x86_64-app", "iPaste_x64.app.tar.gz"],
      ["windows-x86_64", `iPaste_${version}_x64-setup.exe`],
      ["windows-x86_64-nsis", `iPaste_${version}_x64-setup.exe`],
    ];
  },
});

export const NATIVE_GPUI_PREVIEW_CHANNEL = Object.freeze({
  id: "native-gpui-preview",
  isNativeGpui: true,
  manifestFileName: "manifest.json",
  manifestRelPath: "native/preview/manifest.json",
  tagPrefix: "iPaste-gpui-preview-v",
  markGithubLatest: false,
  prerelease: true,
  targetsForVersion(version) {
    return [
      {
        triple: "x86_64-pc-windows-msvc",
        file: `iPaste-gpui_${version}_x86_64-pc-windows-msvc.exe`,
        minOs: "10.0.15063",
      },
      {
        triple: "x86_64-apple-darwin",
        file: `iPaste-gpui_${version}_x86_64-apple-darwin.app.tar.gz`,
        minOs: "10.15.7",
      },
      {
        triple: "aarch64-apple-darwin",
        file: `iPaste-gpui_${version}_aarch64-apple-darwin.app.tar.gz`,
        minOs: "11.0",
      },
    ];
  },
});

export const NATIVE_GPUI_CHANNEL = Object.freeze({
  id: "native-gpui",
  isNativeGpui: true,
  manifestFileName: "latest.json",
  manifestRelPath: "native/latest.json",
  tagPrefix: "iPaste-gpui-v",
  markGithubLatest: false,
  prerelease: false,
  targetsForVersion(version) {
    return [
      {
        triple: "x86_64-pc-windows-msvc",
        file: `iPaste-gpui_${version}_x86_64-pc-windows-msvc.exe`,
        minOs: "10.0.15063",
      },
      {
        triple: "x86_64-apple-darwin",
        file: `iPaste-gpui_${version}_x86_64-apple-darwin.app.tar.gz`,
        minOs: "10.15.7",
      },
      {
        triple: "aarch64-apple-darwin",
        file: `iPaste-gpui_${version}_aarch64-apple-darwin.app.tar.gz`,
        minOs: "11.0",
      },
    ];
  },
});

const CHANNELS = new Map([
  [LEGACY_TAURI_CHANNEL.id, LEGACY_TAURI_CHANNEL],
  [NATIVE_GPUI_PREVIEW_CHANNEL.id, NATIVE_GPUI_PREVIEW_CHANNEL],
  [NATIVE_GPUI_CHANNEL.id, NATIVE_GPUI_CHANNEL],
]);

export function resolveReleaseChannel(rawChannel) {
  const id = (rawChannel ?? LEGACY_TAURI_CHANNEL.id).trim() || LEGACY_TAURI_CHANNEL.id;
  const channel = CHANNELS.get(id);
  if (!channel) {
    throw new Error(
      `Unsupported RELEASE_CHANNEL "${id}". Expected one of: ${[...CHANNELS.keys()].join(", ")}.`,
    );
  }
  return channel;
}

export function requiredFilesForChannel(channel, version) {
  const entries = channel.targetsForVersion(version);
  if (!channel.isNativeGpui) {
    return [...new Set(entries.map(([, file]) => file))];
  }
  return [...new Set(entries.map((entry) => entry.file))];
}

/**
 * 读取指定通道对应的轨道版本号：
 * - `native-gpui-preview` / `native-gpui`：从 `apps/ipaste-gpui/Cargo.toml` 读取（兼容期内为 1.0.0）。
 * - `legacy-tauri`：从 `package.json` 读取（兼容期内维持 1.12.1，避免 Semver 降级拒绝）。
 */
export async function readTrackVersion(channel, rootDir = ".") {
  if (channel.isNativeGpui) {
    const cargoPath = path.join(rootDir, "apps/ipaste-gpui/Cargo.toml");
    const content = await readFile(cargoPath, "utf8");
    const match = content.match(/^version\s*=\s*"([^"]+)"/m);
    if (!match) {
      throw new Error(`未能在 ${cargoPath} 中找到 package version 字段`);
    }
    return match[1];
  }
  const pkgPath = path.join(rootDir, "package.json");
  const pkg = JSON.parse(await readFile(pkgPath, "utf8"));
  if (!pkg?.version) {
    throw new Error(`未能在 ${pkgPath} 中找到 version 字段`);
  }
  return pkg.version;
}

/**
 * 解析 minisign 签名（兼容 Tauri 外层 base64 包装与原始四行 minisign 文本），
 * 提取 trusted comment 中的 `version` / `target` / `product` 字段。
 */
export function readSignedTrustedFields(signatureRaw) {
  const trimmed = String(signatureRaw ?? "").trim();
  if (!trimmed) {
    return { version: null, target: null, product: null };
  }
  const text = trimmed.includes("\n")
    ? trimmed
    : Buffer.from(trimmed, "base64").toString("utf8");
  const trustedComment = text
    .split(/\r?\n/)
    .find((line) => line.startsWith("trusted comment: "));
  if (!trustedComment) {
    return { version: null, target: null, product: null };
  }
  const fields = trustedComment
    .slice("trusted comment: ".length)
    .split(/\s+/)
    .filter(Boolean);

  const pick = (key) => {
    const prefix = `${key}:`;
    const found = fields.find((f) => f.startsWith(prefix));
    const val = found ? found.slice(prefix.length) : null;
    return val && val.length > 0 ? val : null;
  };

  return {
    version: pick("version"),
    target: pick("target"),
    product: pick("product"),
  };
}

export function readSignedVersion(signatureRaw) {
  return readSignedTrustedFields(signatureRaw).version;
}

export function verifySignatureRecords({ expectedVersion, records, expectedProduct = "iPaste" }) {
  const cleanExpected = expectedVersion.replace(/^v/, "");
  const failures = [];
  for (const rec of records) {
    const fields = readSignedTrustedFields(rec.content);
    if (!fields.version) {
      failures.push(
        `${rec.file}: signature has no \`version:\` in its trusted comment (Tauri CLI < 2.11.5?)`,
      );
      continue;
    }
    if (fields.version.replace(/^v/, "") !== cleanExpected) {
      failures.push(
        `${rec.file}: signature is bound to version ${fields.version}, expected ${cleanExpected}`,
      );
    }
    if (rec.expectedTarget && fields.target && fields.target !== rec.expectedTarget) {
      failures.push(
        `${rec.file}: signature is bound to target ${fields.target}, expected ${rec.expectedTarget}`,
      );
    }
    if (fields.product && fields.product !== expectedProduct) {
      failures.push(
        `${rec.file}: signature is bound to product ${fields.product}, expected ${expectedProduct}`,
      );
    }
  }
  return failures;
}

/**
 * 校验三平台全齐并构建通道清单：任一平台产物或 `.sig` 缺失或签名版本不匹配时立刻抛错，
 * 绝不产出不完整清单。
 */
export function buildChannelManifest({
  channel,
  repo,
  tag,
  version,
  notes = "",
  filesOnDisk,
  readFileText,
  readFileBytes,
  signingStatus = "signed",
  pubDate = new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
}) {
  const cleanVersion = version.replace(/^v/, "");
  const requiredFiles = requiredFilesForChannel(channel, cleanVersion);
  const missing = requiredFiles
    .flatMap((file) => [file, `${file}.sig`])
    .filter((file) => !filesOnDisk.has(file));

  if (missing.length > 0) {
    throw new Error(
      `Release ${tag} (${channel.id}) is missing updater artifact(s): ${missing.join(", ")}. ` +
        "All three target platforms must be present before finalizing.",
    );
  }

  const signatures = new Map();
  const targetEntries = channel.targetsForVersion(cleanVersion);
  const targetByFile = new Map(
    channel.isNativeGpui ? targetEntries.map((t) => [t.file, t.triple]) : [],
  );

  for (const file of requiredFiles) {
    const raw = readFileText(`${file}.sig`).trim();
    const failures = verifySignatureRecords({
      expectedVersion: cleanVersion,
      records: [
        {
          file: `${file}.sig`,
          content: raw,
          expectedTarget: targetByFile.get(file),
        },
      ],
    });
    if (failures.length > 0) {
      throw new Error(failures.join("; "));
    }
    signatures.set(file, raw);
  }

  if (!channel.isNativeGpui) {
    return {
      manifestFileName: channel.manifestFileName,
      manifest: {
        version: cleanVersion,
        notes,
        pub_date: pubDate,
        platforms: Object.fromEntries(
          targetEntries.map(([platform, file]) => [
            platform,
            {
              signature: signatures.get(file),
              url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(file)}`,
            },
          ]),
        ),
      },
    };
  }

  const targets = {};
  for (const entry of targetEntries) {
    const bytes = readFileBytes(entry.file);
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    targets[entry.triple] = {
      url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(entry.file)}`,
      size: bytes.length,
      sha256,
      signature: signatures.get(entry.file),
      min_os: entry.minOs,
      signing_status: signingStatus,
    };
  }

  return {
    manifestFileName: channel.manifestFileName,
    manifest: {
      product: "iPaste",
      channel: channel.id,
      version: cleanVersion,
      notes,
      pub_date: pubDate,
      targets,
    },
  };
}

/**
 * 规划 R2 镜像对象键与 Cache-Control，并在规划阶段阻止原生通道覆写旧 Tauri `latest.json`。
 */
export function planR2Mirror({ channel, manifestEndpoint, manifest, assetNames }) {
  const endpointUrl = new URL(manifestEndpoint);
  if (endpointUrl.protocol !== "https:") {
    throw new Error("IPASTE_UPDATER_R2_ENDPOINT must use https.");
  }
  if (endpointUrl.search || endpointUrl.hash) {
    throw new Error("IPASTE_UPDATER_R2_ENDPOINT must not include a query string or hash.");
  }

  const manifestKey = trimSlashes(endpointUrl.pathname) || channel.manifestRelPath;
  const manifestFileName = path.posix.basename(manifestKey);
  if (!manifestFileName.endsWith(".json")) {
    throw new Error("IPASTE_UPDATER_R2_ENDPOINT must point to a JSON manifest file.");
  }

  // 硬隔离守卫：原生 GPUI 通道绝不允许覆盖根目录旧 Tauri 的 `latest.json`
  if (channel.isNativeGpui && manifestKey === LEGACY_TAURI_CHANNEL.manifestRelPath) {
    throw new Error(
      `Channel "${channel.id}" cannot overwrite legacy Tauri manifest path "${LEGACY_TAURI_CHANNEL.manifestRelPath}". ` +
        `Use a dedicated prefix such as "${channel.manifestRelPath}".`,
    );
  }
  if (!channel.isNativeGpui && manifestKey.startsWith("native/")) {
    throw new Error(
      `Legacy channel "${channel.id}" cannot write under native channel prefix "${manifestKey}".`,
    );
  }

  const keyPrefix = normalizePrefix(path.posix.dirname(manifestKey));
  const version = String(manifest.version ?? manifest.name ?? "")
    .trim()
    .replace(/^v/, "");
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`Invalid release version in manifest: ${manifest.version}`);
  }
  const releaseId = `v${version}`;
  const releasePrefix = joinKey(keyPrefix, "releases", releaseId);
  const manifestBaseUrl = parentUrl(manifestEndpoint);
  const releaseBaseUrl = appendUrl(manifestBaseUrl, "releases", releaseId);

  const assetSet = new Set(assetNames);
  const patchedManifest = structuredClone(manifest);
  const entries = patchedManifest.targets
    ? Object.values(patchedManifest.targets)
    : patchedManifest.platforms
      ? Object.values(patchedManifest.platforms)
      : [patchedManifest];

  for (const item of entries) {
    if (!item?.url) {
      throw new Error("Manifest entry is missing a package URL.");
    }
    const filename = decodeURIComponent(path.posix.basename(new URL(item.url).pathname));
    if (!assetSet.has(filename)) {
      throw new Error(`Manifest references ${filename}, which is missing from release assets.`);
    }
    item.url = appendUrl(releaseBaseUrl, filename);
  }

  const uploads = [
    ...assetNames.map((name) => ({
      fileName: name,
      key: joinKey(releasePrefix, name),
      cacheControl: "public, max-age=31536000, immutable",
    })),
    {
      fileName: manifestFileName,
      key: joinKey(releasePrefix, manifestFileName),
      cacheControl: "public, max-age=31536000, immutable",
    },
    {
      fileName: manifestFileName,
      key: manifestKey,
      cacheControl: "public, max-age=60",
    },
  ];

  return {
    version,
    releaseId,
    keyPrefix,
    releasePrefix,
    manifestKey,
    manifestFileName,
    patchedManifest,
    uploads,
  };
}

function parentUrl(url) {
  const parsed = new URL(url);
  const segments = parsed.pathname.split("/");
  segments.pop();
  parsed.pathname = segments.join("/") || "/";
  return parsed.toString().replace(/\/$/, "");
}

function appendUrl(baseUrl, ...segments) {
  const base = baseUrl.endsWith("/") ? baseUrl : `${baseUrl}/`;
  return `${base}${segments.map((segment) => encodeURIComponent(segment)).join("/")}`;
}

function joinKey(...parts) {
  return parts
    .filter((part) => part && part !== ".")
    .map((part) => trimSlashes(part))
    .filter(Boolean)
    .join("/");
}

function normalizePrefix(prefix) {
  return prefix === "." ? "" : trimSlashes(prefix);
}

function trimSlashes(value) {
  return String(value).replace(/^\/+|\/+$/g, "");
}
