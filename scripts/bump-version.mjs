import { readFile, writeFile } from "node:fs/promises";
import { createInterface } from "node:readline/promises";
import { stdin as input, stdout as output } from "node:process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const manifests = {
  "ipaste-gpui": "apps/ipaste-gpui/Cargo.toml",
  "mocr-engine": "apps/mocr-engine/Cargo.toml",
  "ipaste-core": "crates/ipaste-core/Cargo.toml",
  "ipaste-platform": "crates/ipaste-platform/Cargo.toml",
  "ipaste-ocr": "crates/ipaste-ocr/Cargo.toml",
  "ipaste-sync": "crates/ipaste-sync/Cargo.toml",
  "ipaste-updater": "crates/ipaste-updater/Cargo.toml",
};

export const WORKSPACE_PACKAGES = Object.keys(manifests);

export const files = {
  packageJson: "package.json",
  packageLock: "package-lock.json",
  cargoLock: "Cargo.lock",
  ...manifests,
};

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

// 稳定版和隔离预览使用同一套工作区版本，写入前先核对所有文件。
export async function assertWorkspaceVersionsAligned(rootDir = ".") {
  const expected = await readCargoTomlVersion(rootDir, manifests["ipaste-gpui"]);
  if (!expected || normalizeVersion(expected) !== expected) {
    throw new Error("Invalid version in apps/ipaste-gpui/Cargo.toml");
  }
  const pkg = await readJson(path.join(rootDir, files.packageJson));
  const lock = await readJson(path.join(rootDir, files.packageLock));
  if (pkg.version !== expected) {
    throw new Error(`Version mismatch in package.json: ${pkg.version} != ${expected}`);
  }
  if (lock.version !== expected || lock.packages?.[""]?.version !== expected) {
    throw new Error(`Version mismatch in package-lock.json, expected ${expected}`);
  }
  for (const rel of Object.values(manifests)) {
    const ver = await readCargoTomlVersion(rootDir, rel);
    if (ver !== expected) {
      throw new Error(`Version mismatch in ${rel}: ${ver ?? "missing"} != ${expected}`);
    }
  }
  const lockContent = await readFile(path.join(rootDir, files.cargoLock), "utf8");
  for (const pkgName of WORKSPACE_PACKAGES) {
    assertCargoLockPackageVersion(lockContent, pkgName, expected);
  }
  return expected;
}

export async function bumpWorkspaceVersion(nextVersionRaw, rootDir = ".") {
  const nextVersion = normalizeVersion(nextVersionRaw);
  if (!nextVersion) {
    throw new Error(`无效版本号：${nextVersionRaw}`);
  }
  const packageJsonPath = path.join(rootDir, files.packageJson);
  const packageLockPath = path.join(rootDir, files.packageLock);
  const cargoLockPath = path.join(rootDir, files.cargoLock);

  const currentVersion = await assertWorkspaceVersionsAligned(rootDir);
  if (nextVersion === currentVersion) return { currentVersion, nextVersion };
  const packageJson = await readJson(packageJsonPath);

  const cargoLock = updateCargoLock(
    await readFile(cargoLockPath, "utf8"),
    nextVersion,
    cargoLockPath,
    WORKSPACE_PACKAGES,
  );
  packageJson.version = nextVersion;
  await writeJson(packageJsonPath, packageJson);
  await updatePackageLock(packageLockPath, nextVersion);

  for (const rel of Object.values(manifests)) {
    await updateCargoToml(path.join(rootDir, rel), nextVersion);
  }
  await writeFile(cargoLockPath, cargoLock);

  return { currentVersion, nextVersion };
}

function escapeRegex(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

async function main() {
  if (process.argv.length > 2) {
    throw new Error("工作区统一升版，请使用 npm run release 并按提示输入版本号。");
  }
  const currentVersion = await assertWorkspaceVersionsAligned();
  const rl = createInterface({ input, output });
  const answer = await rl.question(`当前版本 ${currentVersion}，请输入新版本号（留空取消） `);
  rl.close();
  if (!answer.trim()) return;

  const { nextVersion } = await bumpWorkspaceVersion(answer);
  if (nextVersion === currentVersion) {
    console.log("版本号未变。");
    return;
  }
  console.log(`工作区已更新至 ${nextVersion}。请检查差异、运行测试并提交。稳定版触发标签为 v${nextVersion}。`);
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  main().catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
