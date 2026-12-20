import { readFile, writeFile } from "node:fs/promises";
import { createInterface } from "node:readline/promises";
import { stdin as input, stdout as output } from "node:process";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import path from "node:path";
import { fileURLToPath } from "node:url";

const execFileAsync = promisify(execFile);

export const LEGACY_TAURI_PACKAGES = ["ipaste"];

export const NATIVE_GPUI_PACKAGES = [
  "ipaste-gpui",
  "ipaste-core",
  "ipaste-platform",
  "ipaste-ocr",
  "ipaste-sync",
  "ipaste-updater",
];

export const WORKSPACE_PACKAGES = [
  ...LEGACY_TAURI_PACKAGES,
  ...NATIVE_GPUI_PACKAGES,
];

export const files = {
  packageJson: "package.json",
  packageLock: "package-lock.json",
  tauriConfig: "src-tauri/tauri.conf.json",
  cargoToml: "src-tauri/Cargo.toml",
  gpuiCargoToml: "apps/ipaste-gpui/Cargo.toml",
  coreCargoToml: "crates/ipaste-core/Cargo.toml",
  platformCargoToml: "crates/ipaste-platform/Cargo.toml",
  ocrCargoToml: "crates/ipaste-ocr/Cargo.toml",
  syncCargoToml: "crates/ipaste-sync/Cargo.toml",
  updaterCargoToml: "crates/ipaste-updater/Cargo.toml",
  cargoLock: "Cargo.lock",
};

const LEGACY_CARGO_TOML_KEYS = ["cargoToml"];

const NATIVE_CARGO_TOML_KEYS = [
  "gpuiCargoToml",
  "coreCargoToml",
  "platformCargoToml",
  "ocrCargoToml",
  "syncCargoToml",
  "updaterCargoToml",
];

const CARGO_TOML_KEYS = [...LEGACY_CARGO_TOML_KEYS, ...NATIVE_CARGO_TOML_KEYS];

const versionPattern =
  /^v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?)$/;

export function normalizeVersion(value) {
  const trimmed = String(value ?? "").trim();
  const match = trimmed.match(versionPattern);
  return match?.[1] ?? null;
}

async function readJson(filePath) {
  return JSON.parse(await readFile(filePath, "utf8"));
}

async function writeJson(filePath, data) {
  await writeFile(filePath, `${JSON.stringify(data, null, 2)}\n`);
}

async function updatePackageLock(filePath, version) {
  const packageLock = await readJson(filePath);
  packageLock.version = version;

  if (packageLock.packages?.[""]) {
    packageLock.packages[""].version = version;
  }

  await writeJson(filePath, packageLock);
}

async function updateCargoToml(filePath, version) {
  const cargoToml = await readFile(filePath, "utf8");
  const updated = cargoToml.replace(
    /^version\s*=\s*"[^"]+"/m,
    `version = "${version}"`,
  );

  if (updated === cargoToml && !new RegExp(`^version\\s*=\\s*"${escapeRegex(version)}"`, "m").test(cargoToml)) {
    throw new Error(`未能在 ${filePath} 中找到 package version 字段`);
  }

  await writeFile(filePath, updated);
}

async function getCurrentBranch() {
  try {
    const { stdout } = await execFileAsync("git", ["branch", "--show-current"]);
    return stdout.trim() || "main";
  } catch {
    return "main";
  }
}

export function updateCargoLock(
  cargoLock,
  version,
  cargoLockLabel = files.cargoLock,
  packages = WORKSPACE_PACKAGES,
) {
  let next = cargoLock;
  for (const pkgName of packages) {
    const pattern = new RegExp(
      `^(\\[\\[package\\]\\]\\r?\\nname = "${pkgName}"\\r?\\nversion = ")[^"]+("\\r?$)`,
      "m",
    );
    if (!pattern.test(next)) {
      throw new Error(`未能在 ${cargoLockLabel} 中找到 ${pkgName} 的版本字段`);
    }
    next = next.replace(pattern, (_match, prefix, suffix) => `${prefix}${version}${suffix}`);
  }
  return next;
}

async function readCargoTomlVersion(rootDir, rel) {
  const content = await readFile(path.join(rootDir, rel), "utf8");
  const match = content.match(/^version\s*=\s*"([^"]+)"/m);
  return match?.[1] ?? null;
}

function assertCargoLockPackageVersion(lockContent, pkgName, expected) {
  const pattern = new RegExp(
    `^\\[\\[package\\]\\]\\r?\\nname = "${pkgName}"\\r?\\nversion = "([^"]+)"\\r?$`,
    "m",
  );
  const match = lockContent.match(pattern);
  if (!match || match[1] !== expected) {
    throw new Error(`Version mismatch in Cargo.lock for ${pkgName}: ${match?.[1] ?? "missing"} != ${expected}`);
  }
}

/**
 * 校验双轨版本一致性（兼容期内原生 GPUI 1.0.0 与旧 Tauri 桥接轨 1.12.1 各自内部对齐）。
 * - `track = "legacy"`：返回旧 Tauri 轨版本。
 * - `track = "native"`：返回原生 GPUI 轨版本。
 * - `track = "all"`：返回 `{ legacy, native }`。
 */
export async function assertTrackVersionsAligned(track = "all", rootDir = ".") {
  if (!["legacy", "native", "all"].includes(track)) {
    throw new Error(`不支持的 track "${track}"，预期 legacy / native / all`);
  }
  const lockContent = await readFile(path.join(rootDir, files.cargoLock), "utf8");

  let legacyVersion = null;
  if (track === "legacy" || track === "all") {
    const pkg = await readJson(path.join(rootDir, files.packageJson));
    legacyVersion = pkg.version;
    const pkgLock = await readJson(path.join(rootDir, files.packageLock));
    if (pkgLock.version !== legacyVersion) {
      throw new Error(`Version mismatch: ${files.packageLock} (${pkgLock.version}) != ${legacyVersion}`);
    }
    if (pkgLock.packages?.[""] && pkgLock.packages[""].version !== legacyVersion) {
      throw new Error(
        `Version mismatch: ${files.packageLock}#packages[""] (${pkgLock.packages[""].version}) != ${legacyVersion}`,
      );
    }
    const tauri = await readJson(path.join(rootDir, files.tauriConfig));
    if (tauri.version !== legacyVersion) {
      throw new Error(`Version mismatch: ${files.tauriConfig} (${tauri.version}) != ${legacyVersion}`);
    }
    for (const key of LEGACY_CARGO_TOML_KEYS) {
      const rel = files[key];
      const ver = await readCargoTomlVersion(rootDir, rel);
      if (ver !== legacyVersion) {
        throw new Error(`Version mismatch: ${rel} (${ver ?? "missing"}) != ${legacyVersion}`);
      }
    }
    for (const pkgName of LEGACY_TAURI_PACKAGES) {
      assertCargoLockPackageVersion(lockContent, pkgName, legacyVersion);
    }
  }

  let nativeVersion = null;
  if (track === "native" || track === "all") {
    const expected = await readCargoTomlVersion(rootDir, files.gpuiCargoToml);
    if (!expected) {
      throw new Error(`Missing version in ${files.gpuiCargoToml}`);
    }
    nativeVersion = expected;
    for (const key of NATIVE_CARGO_TOML_KEYS) {
      const rel = files[key];
      const ver = await readCargoTomlVersion(rootDir, rel);
      if (ver !== expected) {
        throw new Error(`Version mismatch: ${rel} (${ver ?? "missing"}) != ${expected}`);
      }
    }
    for (const pkgName of NATIVE_GPUI_PACKAGES) {
      assertCargoLockPackageVersion(lockContent, pkgName, expected);
    }
  }

  if (track === "legacy") return legacyVersion;
  if (track === "native") return nativeVersion;
  return { legacy: legacyVersion, native: nativeVersion };
}

export async function assertWorkspaceVersionsAligned(rootDir = ".") {
  const pkg = await readJson(path.join(rootDir, files.packageJson));
  const expected = pkg.version;
  const tauri = await readJson(path.join(rootDir, files.tauriConfig));
  if (tauri.version !== expected) {
    throw new Error(`Version mismatch: ${files.tauriConfig} (${tauri.version}) != ${expected}`);
  }
  for (const key of CARGO_TOML_KEYS) {
    const rel = files[key];
    const ver = await readCargoTomlVersion(rootDir, rel);
    if (ver !== expected) {
      throw new Error(`Version mismatch: ${rel} (${ver ?? "missing"}) != ${expected}`);
    }
  }
  const lockContent = await readFile(path.join(rootDir, files.cargoLock), "utf8");
  for (const pkgName of WORKSPACE_PACKAGES) {
    assertCargoLockPackageVersion(lockContent, pkgName, expected);
  }
  return expected;
}

export async function bumpTrackVersion(track, nextVersionRaw, rootDir = ".") {
  if (!["legacy", "native", "all"].includes(track)) {
    throw new Error(`不支持的 track "${track}"，预期 legacy / native / all`);
  }
  const nextVersion = normalizeVersion(nextVersionRaw);
  if (!nextVersion) {
    throw new Error(`无效版本号：${nextVersionRaw}`);
  }

  if (track === "all") {
    return bumpWorkspaceVersion(nextVersion, rootDir);
  }

  const cargoLockPath = path.join(rootDir, files.cargoLock);
  if (track === "native") {
    const currentVersion = await readCargoTomlVersion(rootDir, files.gpuiCargoToml);
    const cargoLock = updateCargoLock(
      await readFile(cargoLockPath, "utf8"),
      nextVersion,
      cargoLockPath,
      NATIVE_GPUI_PACKAGES,
    );
    for (const key of NATIVE_CARGO_TOML_KEYS) {
      await updateCargoToml(path.join(rootDir, files[key]), nextVersion);
    }
    await writeFile(cargoLockPath, cargoLock);
    return { track, currentVersion, nextVersion };
  }

  const packageJsonPath = path.join(rootDir, files.packageJson);
  const packageLockPath = path.join(rootDir, files.packageLock);
  const tauriConfigPath = path.join(rootDir, files.tauriConfig);
  const packageJson = await readJson(packageJsonPath);
  const currentVersion = packageJson.version;

  const cargoLock = updateCargoLock(
    await readFile(cargoLockPath, "utf8"),
    nextVersion,
    cargoLockPath,
    LEGACY_TAURI_PACKAGES,
  );
  packageJson.version = nextVersion;
  await writeJson(packageJsonPath, packageJson);
  await updatePackageLock(packageLockPath, nextVersion);

  const tauriConfig = await readJson(tauriConfigPath);
  tauriConfig.version = nextVersion;
  await writeJson(tauriConfigPath, tauriConfig);

  for (const key of LEGACY_CARGO_TOML_KEYS) {
    await updateCargoToml(path.join(rootDir, files[key]), nextVersion);
  }
  await writeFile(cargoLockPath, cargoLock);

  return { track, currentVersion, nextVersion };
}

export async function bumpWorkspaceVersion(nextVersionRaw, rootDir = ".") {
  const nextVersion = normalizeVersion(nextVersionRaw);
  if (!nextVersion) {
    throw new Error(`无效版本号：${nextVersionRaw}`);
  }
  const packageJsonPath = path.join(rootDir, files.packageJson);
  const packageLockPath = path.join(rootDir, files.packageLock);
  const tauriConfigPath = path.join(rootDir, files.tauriConfig);
  const cargoLockPath = path.join(rootDir, files.cargoLock);

  const packageJson = await readJson(packageJsonPath);
  const currentVersion = packageJson.version;

  const cargoLock = updateCargoLock(
    await readFile(cargoLockPath, "utf8"),
    nextVersion,
    cargoLockPath,
    WORKSPACE_PACKAGES,
  );
  packageJson.version = nextVersion;
  await writeJson(packageJsonPath, packageJson);
  await updatePackageLock(packageLockPath, nextVersion);

  const tauriConfig = await readJson(tauriConfigPath);
  tauriConfig.version = nextVersion;
  await writeJson(tauriConfigPath, tauriConfig);

  for (const key of CARGO_TOML_KEYS) {
    await updateCargoToml(path.join(rootDir, files[key]), nextVersion);
  }
  await writeFile(cargoLockPath, cargoLock);

  return { currentVersion, nextVersion };
}

function escapeRegex(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function parseCliTrack(args) {
  const idx = args.indexOf("--track");
  if (idx === -1) return "native";
  const value = args[idx + 1];
  if (!["native", "legacy", "all"].includes(value)) {
    throw new Error(`--track 仅支持 native | legacy | all，收到：${value ?? "(empty)"}`);
  }
  return value;
}

async function main() {
  const track = parseCliTrack(process.argv.slice(2));
  const aligned = await assertTrackVersionsAligned("all", ".");
  const currentVersion = track === "legacy" ? aligned.legacy : aligned.native;

  const rl = createInterface({ input, output });
  const answer = await rl.question(
    `当前轨道 native=${aligned.native} / legacy=${aligned.legacy}\n请输入 ${track} 轨道的新版本号（当前 ${currentVersion}）：`,
  );
  rl.close();

  const nextVersion = normalizeVersion(answer);

  if (!nextVersion) {
    console.log("未输入有效版本号，已取消。");
    return;
  }

  if (nextVersion === currentVersion) {
    console.log(`${track} 轨道版本号仍为 ${currentVersion}，无需修改。`);
    return;
  }

  await bumpTrackVersion(track, nextVersion, ".");
  const currentBranch = await getCurrentBranch();

  console.log("");
  console.log(`[${track}] 版本号已更新：${currentVersion} -> ${nextVersion}`);
  console.log("");
  console.log("接下来可以这样提交并触发 release actions：");
  console.log("");
  if (track === "native") {
    console.log(
      "  git add apps/ipaste-gpui/Cargo.toml crates/ipaste-core/Cargo.toml crates/ipaste-platform/Cargo.toml crates/ipaste-ocr/Cargo.toml crates/ipaste-sync/Cargo.toml crates/ipaste-updater/Cargo.toml Cargo.lock",
    );
    console.log(`  git commit -m "chore(native): release v${nextVersion}"`);
    console.log(`  git tag iPaste-gpui-v${nextVersion}`);
    console.log(`  git push origin ${currentBranch}`);
    console.log(`  git push origin iPaste-gpui-v${nextVersion}`);
  } else if (track === "legacy") {
    console.log(
      "  git add package.json package-lock.json src-tauri/tauri.conf.json src-tauri/Cargo.toml Cargo.lock",
    );
    console.log(`  git commit -m "chore(legacy): release v${nextVersion}"`);
    console.log(`  git tag v${nextVersion}`);
    console.log(`  git push origin ${currentBranch}`);
    console.log(`  git push origin v${nextVersion}`);
  } else {
    console.log(
      "  git add package.json package-lock.json src-tauri/tauri.conf.json src-tauri/Cargo.toml apps/ipaste-gpui/Cargo.toml crates/ipaste-core/Cargo.toml crates/ipaste-platform/Cargo.toml crates/ipaste-ocr/Cargo.toml crates/ipaste-sync/Cargo.toml crates/ipaste-updater/Cargo.toml Cargo.lock",
    );
    console.log(`  git commit -m "chore: release v${nextVersion}"`);
    console.log(`  git tag v${nextVersion}`);
    console.log(`  git push origin ${currentBranch}`);
    console.log(`  git push origin v${nextVersion}`);
  }
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  main().catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
