import { readFile } from "node:fs/promises";
import { assertWorkspaceVersionsAligned } from "./bump-version.mjs";
import {
  resolveReleaseChannel,
  verifySignatureRecords,
} from "./lib/release-channels.mjs";

// 旧客户端和原生客户端都需要签名中的 version 字段。
// 版本缺失或与目标版本不符时，在发布清单前失败。

const artifactPathsJson = process.env.TAURI_ARTIFACT_PATHS?.trim();
if (!artifactPathsJson) {
  throw new Error("TAURI_ARTIFACT_PATHS is not set.");
}

resolveReleaseChannel(process.env.RELEASE_CHANNEL);
const expectedVersion = (process.env.EXPECTED_VERSION?.trim() || await assertWorkspaceVersionsAligned()).replace(/^v/, "");

const artifactPaths = JSON.parse(artifactPathsJson);
if (!Array.isArray(artifactPaths)) {
  throw new Error("TAURI_ARTIFACT_PATHS must be a JSON array of file paths.");
}

const signatureFiles = artifactPaths.filter((file) => typeof file === "string" && file.endsWith(".sig"));
if (signatureFiles.length === 0) {
  throw new Error(`No updater signature files found in artifact paths: ${artifactPathsJson}`);
}

const records = await Promise.all(
  signatureFiles.map(async (file) => ({
    file,
    content: await readFile(file, "utf8"),
  })),
);
const failures = verifySignatureRecords({
  expectedVersion,
  records,
});
if (failures.length === 0) {
  for (const file of signatureFiles) {
    console.log(`OK ${file} -> version ${expectedVersion}`);
  }
}

if (failures.length > 0) {
  console.error("\nUpdater signature check failed:");
  for (const failure of failures) console.error(`  - ${failure}`);
  console.error(
    `\nrequireSignedVersion is enabled, so these artifacts cannot be installed by existing users. ` +
      `Upgrade @tauri-apps/cli to >= 2.11.5 and rebuild before publishing ${expectedVersion}.`,
  );
  process.exit(1);
}

console.log(`All ${signatureFiles.length} updater signature(s) are bound to version ${expectedVersion}.`);
