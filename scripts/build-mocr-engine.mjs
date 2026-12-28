// 按发布工作流的目标构建独立推理程序，产物保留在 Cargo 的 release 目录。
// 可用 MOCR_BUILD_TARGET=aarch64-apple-darwin 为 Apple Silicon 交叉编译。
import { spawnSync } from "node:child_process";
import process from "node:process";

const buildTarget = process.env.MOCR_BUILD_TARGET ?? "";
const isSupported =
  process.platform === "win32" ||
  (process.platform === "darwin" &&
    (process.arch === "arm64" || buildTarget === "aarch64-apple-darwin"));

if (!isSupported) {
  console.log("build:mocr-engine: non-supported platform, skipping");
  process.exit(0);
}

const cargoArgs = [
  "build",
  "--locked",
  "--release",
  "-p",
  "mocr-engine",
  "--features",
  "onnx",
  "--bin",
  "mocr_engine",
];
if (buildTarget) cargoArgs.push("--target", buildTarget);

const result = spawnSync("cargo", cargoArgs, { stdio: "inherit" });
process.exit(result.status ?? 1);
