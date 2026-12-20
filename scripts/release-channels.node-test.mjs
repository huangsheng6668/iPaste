import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import {
  assertTrackVersionsAligned,
  assertWorkspaceVersionsAligned,
  bumpTrackVersion,
  bumpWorkspaceVersion,
  files as bumpFiles,
} from "./bump-version.mjs";
import {
  LEGACY_TAURI_CHANNEL,
  NATIVE_GPUI_CHANNEL,
  NATIVE_GPUI_PREVIEW_CHANNEL,
  buildChannelManifest,
  planR2Mirror,
  readTrackVersion,
  requiredFilesForChannel,
  resolveReleaseChannel,
  verifySignatureRecords,
} from "./lib/release-channels.mjs";

function makeSig(trustedComment) {
  const body = [
    "untrusted comment: signature from test key",
    "RWTESTSIG",
    `trusted comment: ${trustedComment}`,
    "GLOBALTESTSIG",
  ].join("\n");
  return Buffer.from(body, "utf8").toString("base64");
}

test("legacy Tauri and native GPUI channels have disjoint manifests, tags, and artifact names", () => {
  const v = "1.13.0";
  const legacyFiles = requiredFilesForChannel(LEGACY_TAURI_CHANNEL, v);
  const previewFiles = requiredFilesForChannel(NATIVE_GPUI_PREVIEW_CHANNEL, v);
  const nativeFiles = requiredFilesForChannel(NATIVE_GPUI_CHANNEL, v);

  assert.equal(LEGACY_TAURI_CHANNEL.manifestRelPath, "latest.json");
  assert.notEqual(NATIVE_GPUI_PREVIEW_CHANNEL.manifestRelPath, LEGACY_TAURI_CHANNEL.manifestRelPath);
  assert.notEqual(NATIVE_GPUI_CHANNEL.manifestRelPath, LEGACY_TAURI_CHANNEL.manifestRelPath);
  assert.notEqual(NATIVE_GPUI_PREVIEW_CHANNEL.manifestRelPath, NATIVE_GPUI_CHANNEL.manifestRelPath);

  assert.equal(LEGACY_TAURI_CHANNEL.markGithubLatest, true);
  assert.equal(NATIVE_GPUI_PREVIEW_CHANNEL.markGithubLatest, false);
  assert.equal(NATIVE_GPUI_PREVIEW_CHANNEL.prerelease, true);

  for (const file of previewFiles) {
    assert.ok(!legacyFiles.includes(file), `Native preview file ${file} must not collide with legacy`);
  }
  assert.equal(nativeFiles.length, 3);
  assert.throws(() => resolveReleaseChannel("unknown-channel"), /Unsupported RELEASE_CHANNEL/);
});

test("finalize fails when any of the three required target platforms is missing", () => {
  const version = "1.13.0";
  const allPreviewFiles = requiredFilesForChannel(NATIVE_GPUI_PREVIEW_CHANNEL, version);
  const partial = new Set([
    allPreviewFiles[0],
    `${allPreviewFiles[0]}.sig`,
    allPreviewFiles[1],
    `${allPreviewFiles[1]}.sig`,
  ]);

  assert.throws(
    () =>
      buildChannelManifest({
        channel: NATIVE_GPUI_PREVIEW_CHANNEL,
        repo: "example/iPaste",
        tag: "iPaste-gpui-preview-v1.13.0",
        version,
        filesOnDisk: partial,
        readFileText: () => makeSig(`timestamp:1\tversion:${version}`),
        readFileBytes: () => Buffer.from("bin"),
      }),
    /missing updater artifact/,
  );
});

test("native preview finalize and R2 dry-run stay isolated and never touch latest.json", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "ipaste-finalize-test-"));
  try {
    const version = "1.13.0";
    const previewDir = path.join(dir, "preview");
    await mkdir(previewDir, { recursive: true });

    for (const entry of NATIVE_GPUI_PREVIEW_CHANNEL.targetsForVersion(version)) {
      await writeFile(path.join(previewDir, entry.file), Buffer.from(`bin-${entry.triple}`));
      await writeFile(
        path.join(previewDir, `${entry.file}.sig`),
        makeSig(`timestamp:1766188800\tproduct:iPaste\ttarget:${entry.triple}\tversion:${version}`),
      );
    }

    execFileSync(process.execPath, ["scripts/finalize-release.mjs"], {
      env: {
        ...process.env,
        GITHUB_REPOSITORY: "example/iPaste",
        RELEASE_CHANNEL: "native-gpui-preview",
        RELEASE_TAG: `iPaste-gpui-preview-v${version}`,
        RELEASE_VERSION: version,
        RELEASE_ASSET_DIR: previewDir,
        FINALIZE_DRY_RUN: "1",
      },
      stdio: "pipe",
    });

    const previewManifest = JSON.parse(await readFile(path.join(previewDir, "manifest.json"), "utf8"));
    assert.equal(previewManifest.product, "iPaste");
    assert.equal(previewManifest.channel, "native-gpui-preview");
    assert.equal(previewManifest.version, version);
    assert.deepEqual(Object.keys(previewManifest.targets).sort(), [
      "aarch64-apple-darwin",
      "x86_64-apple-darwin",
      "x86_64-pc-windows-msvc",
    ]);
    assert.equal(previewManifest.targets["x86_64-pc-windows-msvc"].min_os, "10.0.15063");
    assert.equal(previewManifest.targets["x86_64-apple-darwin"].min_os, "10.15.7");
    assert.equal(previewManifest.targets["aarch64-apple-darwin"].min_os, "11.0");

    // R2 dry-run 验证对象键和缓存头
    const dryRunOut = execFileSync(process.execPath, ["scripts/mirror-r2-release.mjs"], {
      env: {
        ...process.env,
        RELEASE_CHANNEL: "native-gpui-preview",
        R2_RELEASE_DIR: previewDir,
        R2_DRY_RUN: "1",
        IPASTE_UPDATER_R2_ENDPOINT: "https://updates.example.invalid/native/preview/manifest.json",
      },
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
    const r2Plan = JSON.parse(dryRunOut);
    assert.equal(r2Plan.channel, "native-gpui-preview");
    assert.equal(r2Plan.manifestKey, "native/preview/manifest.json");
    assert.ok(r2Plan.uploads.every((u) => u.key.startsWith("native/preview/")));

    // configure-updater-endpoints.mjs 绝不为原生通道改写 legacy tauri.conf.json
    assert.throws(() => {
      execFileSync(process.execPath, ["scripts/configure-updater-endpoints.mjs"], {
        env: {
          ...process.env,
          RELEASE_CHANNEL: "native-gpui-preview",
          IPASTE_UPDATER_R2_ENDPOINT: "https://updates.example.invalid/native/preview/manifest.json",
        },
        stdio: "pipe",
      });
    });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("R2 mirror planner isolates native and legacy prefixes and blocks cross-channel overwrites", () => {
  const version = "1.13.0";
  const nativeEntries = NATIVE_GPUI_PREVIEW_CHANNEL.targetsForVersion(version);
  const nativeFiles = nativeEntries.map((e) => e.file);
  const nativeManifest = buildChannelManifest({
    channel: NATIVE_GPUI_PREVIEW_CHANNEL,
    repo: "example/iPaste",
    tag: `iPaste-gpui-preview-v${version}`,
    version,
    filesOnDisk: new Set(nativeFiles.flatMap((f) => [f, `${f}.sig`])),
    readFileText: () => makeSig(`timestamp:1\tversion:${version}`),
    readFileBytes: () => Buffer.from("bin"),
  }).manifest;

  assert.throws(
    () =>
      planR2Mirror({
        channel: NATIVE_GPUI_PREVIEW_CHANNEL,
        manifestEndpoint: "https://updates.example.invalid/latest.json",
        manifest: nativeManifest,
        assetNames: nativeFiles,
      }),
    /cannot overwrite legacy Tauri manifest path/,
  );

  const plan = planR2Mirror({
    channel: NATIVE_GPUI_PREVIEW_CHANNEL,
    manifestEndpoint: "https://updates.example.invalid/native/preview/manifest.json",
    manifest: nativeManifest,
    assetNames: nativeFiles,
  });
  assert.equal(plan.manifestKey, "native/preview/manifest.json");
  assert.ok(plan.uploads.every((u) => u.key.startsWith("native/preview/")));
  assert.equal(
    plan.uploads.find((u) => u.key === "native/preview/manifest.json")?.cacheControl,
    "public, max-age=60",
  );
  assert.equal(
    plan.uploads.find((u) => u.key.includes("/releases/v1.13.0/"))?.cacheControl,
    "public, max-age=31536000, immutable",
  );
});

test("signature verifier rejects missing version comment (Tauri CLI < 2.11.5) and version mismatch", () => {
  const missing = verifySignatureRecords({
    expectedVersion: "1.13.0",
    records: [{ file: "a.sig", content: makeSig("timestamp:1\tfile:a.exe") }],
  });
  assert.equal(missing.length, 1);
  assert.match(missing[0], /Tauri CLI < 2\.11\.5/);

  const mismatch = verifySignatureRecords({
    expectedVersion: "1.13.0",
    records: [{ file: "a.sig", content: makeSig("timestamp:1\tversion:1.12.0") }],
  });
  assert.equal(mismatch.length, 1);
  assert.match(mismatch[0], /expected 1\.13\.0/);
});

test("dual-track bump-version aligns native 1.0.0 and legacy 1.12.1 independently and detects drift", async () => {
  const aligned = await assertTrackVersionsAligned("all", ".");
  assert.deepEqual(aligned, { legacy: "1.12.1", native: "1.0.0" });
  assert.equal(await readTrackVersion(NATIVE_GPUI_CHANNEL, "."), "1.0.0");
  assert.equal(await readTrackVersion(NATIVE_GPUI_PREVIEW_CHANNEL, "."), "1.0.0");
  assert.equal(await readTrackVersion(LEGACY_TAURI_CHANNEL, "."), "1.12.1");

  const sandbox = await mkdtemp(path.join(tmpdir(), "ipaste-bump-test-"));
  try {
    for (const rel of Object.values(bumpFiles)) {
      const dst = path.join(sandbox, rel);
      await mkdir(path.dirname(dst), { recursive: true });
      await writeFile(dst, await readFile(rel));
    }

    // 仅升级原生 GPUI 轨道，旧 Tauri 桥接轨保持 1.12.1 不变
    await bumpTrackVersion("native", "1.0.1", sandbox);
    assert.deepEqual(await assertTrackVersionsAligned("all", sandbox), {
      legacy: "1.12.1",
      native: "1.0.1",
    });

    // 仅升级旧 Tauri 轨道，原生 GPUI 轨保持 1.0.1 不变
    await bumpTrackVersion("legacy", "1.12.2", sandbox);
    assert.deepEqual(await assertTrackVersionsAligned("all", sandbox), {
      legacy: "1.12.2",
      native: "1.0.1",
    });

    // 兼容期结束后统一全工作区升版仍可用且幂等
    await bumpWorkspaceVersion("1.13.0-preview.1", sandbox);
    assert.equal(await assertWorkspaceVersionsAligned(sandbox), "1.13.0-preview.1");
    await bumpWorkspaceVersion("1.13.0-preview.1", sandbox);
    assert.equal(await assertWorkspaceVersionsAligned(sandbox), "1.13.0-preview.1");

    const brokenPath = path.join(sandbox, bumpFiles.updaterCargoToml);
    const broken = (await readFile(brokenPath, "utf8")).replace("1.13.0-preview.1", "0.0.1");
    await writeFile(brokenPath, broken);
    await assert.rejects(() => assertTrackVersionsAligned("native", sandbox), /Version mismatch/);
    await assert.rejects(() => assertWorkspaceVersionsAligned(sandbox), /Version mismatch/);
  } finally {
    await rm(sandbox, { recursive: true, force: true });
  }
});

test("native GPUI v1.0.0 release and preview manifests stay isolated from legacy latest.json", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "ipaste-native-1-0-0-"));
  try {
    const version = "1.0.0";
    for (const [channel, r2Endpoint] of [
      [NATIVE_GPUI_PREVIEW_CHANNEL, "https://updates.example.invalid/native/preview/manifest.json"],
      [NATIVE_GPUI_CHANNEL, "https://updates.example.invalid/native/latest.json"],
    ]) {
      const channelDir = path.join(dir, channel.id);
      await mkdir(channelDir, { recursive: true });
      for (const entry of channel.targetsForVersion(version)) {
        await writeFile(path.join(channelDir, entry.file), Buffer.from(`bin-${entry.triple}`));
        await writeFile(
          path.join(channelDir, `${entry.file}.sig`),
          makeSig(`timestamp:1766188800\tproduct:iPaste\ttarget:${entry.triple}\tversion:${version}`),
        );
      }

      execFileSync(process.execPath, ["scripts/finalize-release.mjs"], {
        env: {
          ...process.env,
          GITHUB_REPOSITORY: "example/iPaste",
          RELEASE_CHANNEL: channel.id,
          RELEASE_ASSET_DIR: channelDir,
          FINALIZE_DRY_RUN: "1",
        },
        stdio: "pipe",
      });

      const manifest = JSON.parse(
        await readFile(path.join(channelDir, channel.manifestFileName), "utf8"),
      );
      assert.equal(manifest.version, "1.0.0");
      assert.equal(manifest.channel, channel.id);

      const dryRunOut = execFileSync(process.execPath, ["scripts/mirror-r2-release.mjs"], {
        env: {
          ...process.env,
          RELEASE_CHANNEL: channel.id,
          R2_RELEASE_DIR: channelDir,
          R2_DRY_RUN: "1",
          IPASTE_UPDATER_R2_ENDPOINT: r2Endpoint,
        },
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
      });
      const r2Plan = JSON.parse(dryRunOut);
      assert.equal(r2Plan.manifestKey, channel.manifestRelPath);
      assert.notEqual(r2Plan.manifestKey, LEGACY_TAURI_CHANNEL.manifestRelPath);
      assert.ok(r2Plan.uploads.every((u) => u.key.startsWith("native/")));
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
