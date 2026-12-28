import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { mkdtemp, readdir, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import { assertWorkspaceVersionsAligned } from "./bump-version.mjs";
import {
  buildChannelManifest,
  resolveReleaseChannel,
} from "./lib/release-channels.mjs";

// 三平台矩阵并发构建时，由本脚本作为唯一写入者收齐并校验全部平台产物，
// 再按显式通道（stable / native-gpui-preview / native-gpui）生成清单并发布。
// 任何平台缺失或签名不带版本都会在此失败，release 保持草稿，用户不可见。

const repo = process.env.GITHUB_REPOSITORY?.trim();
if (!repo) {
  throw new Error("GITHUB_REPOSITORY is not set.");
}

const channel = resolveReleaseChannel(process.env.RELEASE_CHANNEL);
const workspaceVersion = await assertWorkspaceVersionsAligned();
const tag = process.env.RELEASE_TAG?.trim() || `${channel.tagPrefix}${workspaceVersion}`;
const version =
  process.env.RELEASE_VERSION?.trim() ||
  tag.replace(new RegExp(`^${escapeRegex(channel.tagPrefix)}`), "").replace(/^v/, "");
const dryRun = process.env.FINALIZE_DRY_RUN === "1";
const assetDirOverride = process.env.RELEASE_ASSET_DIR?.trim();
const signingStatus = process.env.NATIVE_SIGNING_STATUS?.trim() || "signed";

const assetDir = assetDirOverride || (await downloadAssets(tag));
const filesOnDisk = new Set(await readdir(assetDir));
const release = dryRun ? { body: process.env.RELEASE_NOTES ?? "" } : readRelease(tag);

const { manifestFileName, manifest } = buildChannelManifest({
  channel,
  repo,
  tag,
  version,
  notes: release.body ?? "",
  filesOnDisk,
  readFileText: (name) => readFileSync(path.join(assetDir, name), "utf8"),
  readFileBytes: (name) => readFileSync(path.join(assetDir, name)),
  signingStatus,
});

const manifestPath = path.join(assetDir, manifestFileName);
await writeFile(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
const targetSummary = channel.usesTargetManifest
  ? Object.keys(manifest.targets).join(", ")
  : Object.keys(manifest.platforms).join(", ");
console.log(`Built ${manifestPath} [${channel.id}] for ${version}: ${targetSummary}`);

if (dryRun) {
  console.log("FINALIZE_DRY_RUN=1, skipping upload and publish.");
} else {
  run("gh", ["release", "upload", tag, manifestPath, "--clobber"]);
  const editArgs = ["release", "edit", tag, "--draft=false"];
  if (channel.prerelease) {
    editArgs.push("--prerelease");
  }
  if (channel.markGithubLatest) {
    editArgs.push("--latest");
  }
  run("gh", editArgs);
  console.log(`Published ${tag} [${channel.id}].`);
}

async function downloadAssets(releaseTag) {
  const dir = await mkdtemp(path.join(tmpdir(), "ipaste-release-"));
  run("gh", ["release", "download", releaseTag, "--dir", dir, "--clobber"]);
  return dir;
}

function readRelease(releaseTag) {
  const output = run("gh", ["release", "view", releaseTag, "--json", "body,isDraft"], { encoding: "utf8" });
  return JSON.parse(output);
}

function run(command, args, options = {}) {
  return execFileSync(command, args, {
    stdio: options.encoding ? ["inherit", "pipe", "inherit"] : "inherit",
    ...options,
  });
}

function escapeRegex(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}
