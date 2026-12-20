import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { verifySignatureRecords } from "./lib/release-channels.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const DEFAULT_TAURI_CLI_JS = path.resolve(__dirname, "../node_modules/@tauri-apps/cli/tauri.js");

/**
 * 归一化 minisign 私钥文本：
 * - Tauri 生态（`TAURI_SIGNING_PRIVATE_KEY`）常将两行 minisign 私钥整体再做一次单行 base64 包装；
 * - 若收到无换行单行文本，先尝试 base64 解码为以 `untrusted comment:` 开头的原始 minisign 私钥；
 * - 若已是原始多行私钥文本，直接原样返回。
 */
export function decodeMinisignPrivateKey(rawKey) {
  const trimmed = String(rawKey ?? "").trim();
  if (!trimmed) {
    throw new Error("Signing private key is empty.");
  }
  if (trimmed.includes("\n")) {
    return `${trimmed.replace(/\r\n/g, "\n")}\n`;
  }
  const decoded = Buffer.from(trimmed, "base64").toString("utf8").trim();
  if (!decoded.includes("\n") || !decoded.startsWith("untrusted comment:")) {
    throw new Error("Signing private key is neither raw minisign text nor base64-wrapped minisign key.");
  }
  return `${decoded.replace(/\r\n/g, "\n")}\n`;
}

/**
 * 归一化为 `@tauri-apps/cli` (`tauri signer sign`) 所需的单行 base64 minisign 私钥格式：
 * 既支持已是 base64 包装的 `TAURI_SIGNING_PRIVATE_KEY`，也支持原始多行 minisign 私钥文本。
 */
export function encodeTauriPrivateKey(rawKey) {
  const decodedMultiline = decodeMinisignPrivateKey(rawKey);
  return Buffer.from(decodedMultiline, "utf8").toString("base64");
}

/**
 * 将 `minisign -S` 产出的原始四行签名文本编码为外层单行 base64，
 * 同时兼容旧 Tauri `tauri-plugin-updater`（强制 base64 外层包装）与原生 `ipaste-updater`。
 */
export function encodeTauriCompatibleSignature(rawMinisignSig) {
  const normalized = `${String(rawMinisignSig ?? "").trim().replace(/\r\n/g, "\n")}\n`;
  if (!normalized.startsWith("untrusted comment:")) {
    throw new Error("Unexpected minisign signature output format.");
  }
  return Buffer.from(normalized, "utf8").toString("base64");
}

export function buildTrustedComment({ timestamp, fileName, version, target, product = "iPaste" }) {
  const cleanVersion = String(version).trim().replace(/^v/, "");
  const parts = [
    `timestamp:${timestamp}`,
    `file:${fileName}`,
    `product:${product}`,
  ];
  if (target) {
    parts.push(`target:${target}`);
  }
  parts.push(`version:${cleanVersion}`);
  return parts.join("\t");
}

export function parseSignerCliArgs(argv) {
  const positional = [];
  let engine = "auto";
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (token === "--engine") {
      engine = argv[i + 1] ?? "";
      i += 1;
      continue;
    }
    if (token.startsWith("--engine=")) {
      engine = token.slice("--engine=".length);
      continue;
    }
    positional.push(token);
  }
  if (!["auto", "tauri", "minisign"].includes(engine)) {
    throw new Error(`Unsupported signer engine "${engine}". Expected auto | tauri | minisign.`);
  }
  return {
    engine,
    artifactPath: positional[0]?.trim() || "",
    version: (process.env.EXPECTED_VERSION || positional[1] || "").trim().replace(/^v/, ""),
    target: (process.env.SIGN_TARGET || positional[2] || "").trim(),
  };
}

function resolveSigningCredentials() {
  const nativeKey = process.env.IPASTE_NATIVE_SIGNING_PRIVATE_KEY?.trim();
  if (nativeKey) {
    return {
      rawPrivateKey: nativeKey,
      password: process.env.IPASTE_NATIVE_SIGNING_PRIVATE_KEY_PASSWORD ?? "",
    };
  }
  const tauriKey = process.env.TAURI_SIGNING_PRIVATE_KEY?.trim();
  if (tauriKey) {
    return {
      rawPrivateKey: tauriKey,
      password: process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "",
    };
  }
  throw new Error(
    "Missing signing private key: set TAURI_SIGNING_PRIVATE_KEY or IPASTE_NATIVE_SIGNING_PRIVATE_KEY.",
  );
}

function signWithTauriCli({ artifactPath, version, rawPrivateKey, password, tauriCliJs = DEFAULT_TAURI_CLI_JS }) {
  if (!existsSync(tauriCliJs)) {
    throw new Error(`@tauri-apps/cli entrypoint not found at ${tauriCliJs}; run npm ci first.`);
  }
  const normalizedB64Key = encodeTauriPrivateKey(rawPrivateKey);
  const args = [tauriCliJs, "signer", "sign", "--app-version", version, artifactPath];
  const env = {
    ...process.env,
    CI: "true",
    TAURI_SIGNING_PRIVATE_KEY: normalizedB64Key,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password ?? "",
  };
  execFileSync(process.execPath, args, {
    env,
    stdio: ["ignore", "inherit", "inherit"],
  });
  const outSigPath = `${artifactPath}.sig`;
  if (!existsSync(outSigPath)) {
    throw new Error(`Expected signature file was not created by tauri signer: ${outSigPath}`);
  }
  return {
    outSigPath,
    sigContent: readFileSync(outSigPath, "utf8").trim(),
  };
}

function signWithMinisignCli({ artifactPath, version, target, rawPrivateKey, password }) {
  const keyText = decodeMinisignPrivateKey(rawPrivateKey);
  const workDir = mkdtempSync(path.join(tmpdir(), "ipaste-sign-"));
  try {
    const keyFile = path.join(workDir, "minisign.key");
    const rawSigFile = path.join(workDir, "raw.sig");
    writeFileSync(keyFile, keyText, { encoding: "utf8", mode: 0o600 });
    try {
      chmodSync(keyFile, 0o600);
    } catch {
      // Windows 忽略 POSIX chmod
    }

    const trustedComment = buildTrustedComment({
      timestamp: Math.floor(Date.now() / 1000),
      fileName: path.basename(artifactPath),
      version,
      target,
    });

    execFileSync(
      "minisign",
      ["-S", "-s", keyFile, "-m", artifactPath, "-x", rawSigFile, "-t", trustedComment],
      {
        input: `${password}\n`,
        stdio: ["pipe", "inherit", "inherit"],
      },
    );

    const rawSig = readFileSync(rawSigFile, "utf8");
    const wrappedSig = encodeTauriCompatibleSignature(rawSig);
    const outSigPath = `${artifactPath}.sig`;
    writeFileSync(outSigPath, `${wrappedSig}\n`, "utf8");
    return {
      outSigPath,
      sigContent: wrappedSig,
    };
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

function main() {
  const { engine, artifactPath, version, target } = parseSignerCliArgs(process.argv.slice(2));
  if (!artifactPath || !version) {
    throw new Error(
      "Usage: node scripts/sign-updater-artifact.mjs [--engine auto|tauri|minisign] <artifact_path> <version> [target_triple]",
    );
  }

  const { rawPrivateKey, password } = resolveSigningCredentials();
  const chosenEngine =
    engine === "auto"
      ? (existsSync(DEFAULT_TAURI_CLI_JS) ? "tauri" : "minisign")
      : engine;

  const { outSigPath, sigContent } =
    chosenEngine === "tauri"
      ? signWithTauriCli({ artifactPath, version, rawPrivateKey, password })
      : signWithMinisignCli({ artifactPath, version, target, rawPrivateKey, password });

  const failures = verifySignatureRecords({
    expectedVersion: version,
    records: [
      {
        file: outSigPath,
        content: sigContent,
        expectedTarget: chosenEngine === "minisign" && target ? target : undefined,
      },
    ],
  });
  if (failures.length > 0) {
    throw new Error(`Signed artifact self-check failed: ${failures.join("; ")}`);
  }
  console.log(`Signed ${artifactPath} -> ${outSigPath} (engine:${chosenEngine}, version:${version})`);
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  try {
    main();
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}
