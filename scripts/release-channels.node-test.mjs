import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import {
  assertWorkspaceVersionsAligned,
  bumpWorkspaceVersion,
  files as bumpFiles,
} from "./bump-version.mjs";
import {
  STABLE_CHANNEL,
  NATIVE_GPUI_CHANNEL,
  NATIVE_GPUI_PREVIEW_CHANNEL,
  buildChannelManifest,
  planR2Mirror,
  readSignedTrustedFields,
  requiredFilesForChannel,
  resolveReleaseChannel,
  verifySignatureRecords,
} from "./lib/release-channels.mjs";
import {
  buildTrustedComment,
  decodeMinisignPrivateKey,
  encodeTauriCompatibleSignature,
  encodeTauriPrivateKey,
  parseSignerCliArgs,
} from "./sign-updater-artifact.mjs";

function makeSig(trustedComment) {
  const body = [
    "untrusted comment: signature from test key",
    "RWTESTSIG",
    `trusted comment: ${trustedComment}`,
    "GLOBALTESTSIG",
  ].join("\n");
  return Buffer.from(body, "utf8").toString("base64");
}

test("stable and isolated GPUI channels have disjoint manifests, tags, and artifact names", () => {
  const v = "1.13.0";
  const stableFiles = requiredFilesForChannel(STABLE_CHANNEL, v);
  const previewFiles = requiredFilesForChannel(NATIVE_GPUI_PREVIEW_CHANNEL, v);
  const nativeFiles = requiredFilesForChannel(NATIVE_GPUI_CHANNEL, v);

  assert.equal(STABLE_CHANNEL.manifestRelPath, "latest.json");
  assert.notEqual(NATIVE_GPUI_PREVIEW_CHANNEL.manifestRelPath, STABLE_CHANNEL.manifestRelPath);
  assert.notEqual(NATIVE_GPUI_CHANNEL.manifestRelPath, STABLE_CHANNEL.manifestRelPath);
  assert.notEqual(NATIVE_GPUI_PREVIEW_CHANNEL.manifestRelPath, NATIVE_GPUI_CHANNEL.manifestRelPath);

  assert.equal(STABLE_CHANNEL.markGithubLatest, true);
  assert.equal(NATIVE_GPUI_PREVIEW_CHANNEL.markGithubLatest, false);
  assert.equal(NATIVE_GPUI_PREVIEW_CHANNEL.prerelease, true);

  for (const file of previewFiles) {
    assert.ok(!stableFiles.includes(file), `Native preview file ${file} must not collide with stable`);
  }
  assert.equal(nativeFiles.length, 3);
  assert.throws(() => resolveReleaseChannel("unknown-channel"), /Unsupported RELEASE_CHANNEL/);
});

test("stable GPUI artifacts preserve the installed updater contract and mirror layout", async () => {
  const version = await assertWorkspaceVersionsAligned();
  const channel = resolveReleaseChannel();
  assert.equal(channel, STABLE_CHANNEL);
  assert.equal(resolveReleaseChannel("legacy-tauri"), channel);
  const dir = await mkdtemp(path.join(tmpdir(), "ipaste-stable-test-"));
  const packages = {
    "windows-x86_64": [`iPaste_${version}_x64-setup.exe`, "nsis"],
    "darwin-aarch64": ["iPaste_aarch64.app.tar.gz", "app"],
    "darwin-x86_64": ["iPaste_x64.app.tar.gz", "app"],
  };
  const assetNames = Object.values(packages).map(([name]) => name);
  try {
    for (const file of assetNames) {
      await writeFile(path.join(dir, file), "fixture");
      await writeFile(path.join(dir, `${file}.sig`), makeSig(`timestamp:1\tfile:${file}\tversion:${version}`));
    }
    execFileSync(process.execPath, ["scripts/finalize-release.mjs"], {
      env: {
        ...process.env,
        GITHUB_REPOSITORY: "example/iPaste",
        RELEASE_CHANNEL: "",
        RELEASE_TAG: "",
        RELEASE_VERSION: "",
        RELEASE_ASSET_DIR: dir,
        FINALIZE_DRY_RUN: "1",
      },
      stdio: "pipe",
    });
    const manifest = JSON.parse(await readFile(path.join(dir, "latest.json"), "utf8"));
    assert.equal(manifest.version, version);
    assert.equal(Object.keys(manifest.platforms).length, 6);
    for (const [platform, [file, suffix]] of Object.entries(packages)) {
      const entry = manifest.platforms[platform];
      assert.deepEqual(manifest.platforms[`${platform}-${suffix}`], entry);
      assert.equal(entry.url, `https://github.com/example/iPaste/releases/download/iPaste-v${version}/${file}`);
      assert.equal(entry.signature, await readFile(path.join(dir, `${file}.sig`), "utf8"));
    }
    const plan = planR2Mirror({
      channel, manifest, assetNames, manifestEndpoint: "https://updates.example.invalid/latest.json",
    });
    assert.equal(plan.manifestKey, "latest.json");
    assert.equal(plan.releasePrefix, `releases/v${version}`);
    assert.throws(() => planR2Mirror({
      channel, manifest, assetNames, manifestEndpoint: "https://updates.example.invalid/native/latest.json",
    }), /cannot write under native/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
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
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("R2 mirror planner isolates native and stable prefixes and blocks cross-channel overwrites", () => {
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
    /cannot overwrite stable manifest path/,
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

test("one workspace version covers the desktop, sidecar, crates and both lockfiles", async () => {
  const expectedVersion = JSON.parse(await readFile("package.json", "utf8")).version;
  assert.equal(await assertWorkspaceVersionsAligned("."), expectedVersion);
  const sandbox = await mkdtemp(path.join(tmpdir(), "ipaste-bump-test-"));
  try {
    for (const rel of Object.values(bumpFiles)) {
      const dst = path.join(sandbox, rel);
      await mkdir(path.dirname(dst), { recursive: true });
      await writeFile(dst, await readFile(rel));
    }

    await bumpWorkspaceVersion("v9.10.0-preview.1", sandbox);
    assert.equal(await assertWorkspaceVersionsAligned(sandbox), "9.10.0-preview.1");
    const sidecarManifest = path.join(sandbox, "apps/mocr-engine/Cargo.toml");
    assert.match(await readFile(sidecarManifest, "utf8"), /^version = "9\.10\.0-preview\.1"$/m);
    await bumpWorkspaceVersion("9.10.0-preview.1", sandbox);
    assert.equal(await assertWorkspaceVersionsAligned(sandbox), "9.10.0-preview.1");

    for (const rel of [bumpFiles.packageLock, bumpFiles.cargoLock]) {
      const file = path.join(sandbox, rel);
      const original = await readFile(file, "utf8");
      await writeFile(file, original.replace("9.10.0-preview.1", "0.0.1"));
      await assert.rejects(() => bumpWorkspaceVersion("9.10.1", sandbox), /Version mismatch/);
      await writeFile(file, original);
      assert.equal(await assertWorkspaceVersionsAligned(sandbox), "9.10.0-preview.1");
    }

    const brokenPath = path.join(sandbox, bumpFiles["ipaste-updater"]);
    const broken = (await readFile(brokenPath, "utf8")).replace("9.10.0-preview.1", "0.0.1");
    await writeFile(brokenPath, broken);
    await assert.rejects(() => assertWorkspaceVersionsAligned(sandbox), /Version mismatch/);
  } finally {
    await rm(sandbox, { recursive: true, force: true });
  }
});

test("native GPUI release and preview manifests stay isolated from stable latest.json", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "ipaste-native-release-"));
  try {
    const version = await assertWorkspaceVersionsAligned();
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
      assert.equal(manifest.version, version);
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
      assert.notEqual(r2Plan.manifestKey, STABLE_CHANNEL.manifestRelPath);
      assert.ok(r2Plan.uploads.every((u) => u.key.startsWith("native/")));
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("sign-updater-artifact helpers normalize base64 keys, wrap signatures, and pass verifier roundtrip", () => {
  const rawKey = "untrusted comment: minisign encrypted secret key\nRWQTESTKEYPAYLOAD\n";
  const b64Key = Buffer.from(rawKey, "utf8").toString("base64");
  assert.equal(decodeMinisignPrivateKey(rawKey), rawKey);
  assert.equal(decodeMinisignPrivateKey(b64Key), rawKey);
  assert.equal(encodeTauriPrivateKey(rawKey), b64Key);
  assert.equal(encodeTauriPrivateKey(b64Key), b64Key);
  assert.throws(() => decodeMinisignPrivateKey(""), /empty/);
  assert.throws(() => decodeMinisignPrivateKey("not-a-valid-key"), /neither raw minisign/);

  const comment = buildTrustedComment({
    timestamp: 1766188800,
    fileName: "iPaste_1.14.0_x64-setup.exe",
    version: "v1.14.0",
    target: "x86_64-pc-windows-msvc",
  });
  assert.equal(
    comment,
    "timestamp:1766188800\tfile:iPaste_1.14.0_x64-setup.exe\tproduct:iPaste\ttarget:x86_64-pc-windows-msvc\tversion:1.14.0",
  );

  const rawSig = [
    "untrusted comment: signature from minisign secret key",
    "RWTESTSIG",
    `trusted comment: ${comment}`,
    "GLOBALTESTSIG",
  ].join("\n");
  const wrapped = encodeTauriCompatibleSignature(rawSig);
  const fields = readSignedTrustedFields(wrapped);
  assert.deepEqual(fields, {
    version: "1.14.0",
    target: "x86_64-pc-windows-msvc",
    product: "iPaste",
  });
  assert.deepEqual(
    verifySignatureRecords({
      expectedVersion: "1.14.0",
      records: [{ file: "a.sig", content: wrapped, expectedTarget: "x86_64-pc-windows-msvc" }],
    }),
    [],
  );

  assert.deepEqual(parseSignerCliArgs(["--engine", "tauri", "dist/a.exe", "v1.14.0", "x86_64-pc-windows-msvc"]), {
    engine: "tauri",
    artifactPath: "dist/a.exe",
    version: "1.14.0",
    target: "x86_64-pc-windows-msvc",
  });
  assert.throws(() => parseSignerCliArgs(["--engine=invalid", "a.exe", "1.14.0"]), /Unsupported signer engine/);
});

test("sign-updater-artifact CLI signs both unencrypted and password-protected keys non-interactively via tauri engine", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "ipaste-cli-sign-test-"));
  try {
    const payload = path.join(dir, "iPaste_1.14.0_x64-setup.exe");
    await writeFile(payload, Buffer.from("synthetic-installer-bytes"));

    for (const { label, password } of [
      { label: "unencrypted", password: "" },
      { label: "encrypted", password: "test-pass-123" },
    ]) {
      const keyPath = path.join(dir, `${label}.key`);
      const genArgs = ["node_modules/@tauri-apps/cli/tauri.js", "signer", "generate", "-w", keyPath, "--ci", "-f"];
      if (password) {
        genArgs.push("-p", password);
      }
      execFileSync(process.execPath, genArgs, { stdio: "ignore" });
      const b64Key = (await readFile(keyPath, "utf8")).trim();

      execFileSync(
        process.execPath,
        ["scripts/sign-updater-artifact.mjs", "--engine", "tauri", payload, "1.14.0", "x86_64-pc-windows-msvc"],
        {
          env: {
            ...process.env,
            TAURI_SIGNING_PRIVATE_KEY: b64Key,
            TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password,
          },
          stdio: "pipe",
        },
      );

      execFileSync(process.execPath, ["scripts/verify-updater-signatures.mjs"], {
        env: {
          ...process.env,
          EXPECTED_VERSION: "1.14.0",
          TAURI_ARTIFACT_PATHS: JSON.stringify([`${payload}.sig`]),
        },
        stdio: "pipe",
      });
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("GPUI NSIS installer reuses the legacy Tauri install directory when updating", async () => {
  const script = await readFile(new URL("./nsis/ipaste-gpui.nsi", import.meta.url), "utf8");
  const onInitStart = script.indexOf("Function .onInit");
  const onInit = script.slice(onInitStart, script.indexOf("FunctionEnd", onInitStart));

  // 旧 Tauri 版 NSIS 把安装目录记在这个键；不沿用会把更新装到别处，
  // 旧版开机自启后每次重启又提示更新。旧键指向的目录已不存在时不沿用。
  assert.match(onInit, /ReadRegStr \$R0 HKCU "Software\\ipaste\\iPaste" ""/);
  assert.match(onInit, /\$\{AndIf\} \$\{FileExists\} "\$R0\\iPaste\.exe"/);
  assert.match(onInit, /StrCpy \$INSTDIR \$R0/);
  assert.match(script, /WriteRegStr HKCU "Software\\ipaste\\iPaste" "" "\$INSTDIR"/);
});

test("GPUI NSIS installer replaces the exe atomically and aborts instead of relaunching a stale binary", async () => {
  const script = await readFile(new URL("./nsis/ipaste-gpui.nsi", import.meta.url), "utf8");

  // 静默模式下 File 覆盖被占用的文件会静默跳过，随后启动的还是旧版本。
  assert.match(script, /File "\/oname=iPaste\.exe\.new" "\$\{GPUI_EXE\}"/);
  assert.doesNotMatch(script, /File "\/oname=iPaste\.exe" "\$\{GPUI_EXE\}"/);

  // 替换失败要重试，最终仍失败则带错误码中止，而不是继续往下走去启动程序。
  const loopStart = script.indexOf("replace_loop:");
  const loopEnd = script.indexOf("replace_done:", loopStart);
  const replaceBlock = script.slice(loopStart, loopEnd);
  assert.match(replaceBlock, /Sleep 500/);
  assert.match(replaceBlock, /SetErrorLevel 2/);
  assert.match(replaceBlock, /Abort /);

  // 卸载只删自己的注册表值，不整键删除（键名不分大小写，整键删除会波及并排安装的旧版）。
  const uninstallStart = script.indexOf('Section "Uninstall"');
  const uninstall = script.slice(uninstallStart);
  assert.doesNotMatch(uninstall, /DeleteRegKey HKCU "Software\\iPaste"\s*$/m);
  assert.match(uninstall, /DeleteRegKey \/ifempty HKCU "Software\\iPaste"/);
});
