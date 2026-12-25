#!/usr/bin/env node
// 发布看门狗：只重跑「拿不到构建机」而失败的发布，其余一律不碰。
//
// 背景：GitHub 托管的 macOS 构建机自 2026-12 起容量紧张，排队约 15 分钟仍没有机器接单的
// 任务会被调度器取消，注释写 "The job was not acquired by Runner of type hosted even after
// multiple attempts"，发布因此停在草稿。这类失败与仓库无关，重新排队即可恢复。
//
// 判定同时看三个信号，缺一不认：任务结论为 cancelled、runner_id 为 0 且没有任何步骤、
// 注释含 not acquired by Runner。真实构建失败、人工取消都不会命中。
//
// 保护：
// - run_attempt 达到上限或首次尝试超过时效后不再重试；
// - 已有不低于本版本的正式发布时不再重试，避免把旧版本重新置为 latest；
// - 注释读不到、发布状态查不到时一律不重试，留给维护者。
//
// 用法：GH_TOKEN=<token> GH_REPO=<owner/repo> node scripts/release-runner-watchdog.mjs \
//         [--dry-run] [--workflow release.yml] [--max-attempts 24] [--max-age-hours 24]
// --dry-run 只打印判定，不发任何写请求；公开仓库可不带 GH_TOKEN 做 dry-run。

import path from "node:path";
import { fileURLToPath } from "node:url";

export const NOT_ACQUIRED_MARKER = "not acquired by Runner";
export const DEFAULT_WORKFLOW = "release.yml";
export const DEFAULT_MAX_ATTEMPTS = 24;
export const DEFAULT_MAX_AGE_HOURS = 24;

const FAILED_RUN_CONCLUSIONS = new Set(["failure", "cancelled"]);
const SETTLED_JOB_CONCLUSIONS = new Set(["success", "skipped"]);
const HOUR_MS = 3_600_000;

export function parseVersionTag(tag) {
  // 只认 `vX.Y.Z` 和 `<名称>-vX.Y.Z`；分支名与 `iPaste-gpui-v*`（另一条发布通道）都不算
  const match = typeof tag === "string" ? tag.match(/^(?:[A-Za-z]+-)?v(\d+)\.(\d+)\.(\d+)$/) : null;
  return match ? match.slice(1).map(Number) : null;
}

export function compareVersions(left, right) {
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    const difference = (left[index] ?? 0) - (right[index] ?? 0);
    if (difference !== 0) return Math.sign(difference);
  }
  return 0;
}

export function isNeverAcquiredJob(job, annotationMessages) {
  return (
    job?.conclusion === "cancelled" &&
    (job.runner_id ?? 0) === 0 &&
    Array.isArray(job.steps) &&
    job.steps.length === 0 &&
    Array.isArray(annotationMessages) &&
    annotationMessages.some((message) => typeof message === "string" && message.includes(NOT_ACQUIRED_MARKER))
  );
}

/**
 * 运行级排查：返回 null 表示可以继续看任务明细，否则返回不重试的原因。
 * 这些判断都不需要读任务明细，先过一遍可以少打 API。
 */
export function runLevelVerdict({
  run,
  latestReleaseTag = null,
  now,
  maxAttempts = DEFAULT_MAX_ATTEMPTS,
  maxAgeHours = DEFAULT_MAX_AGE_HOURS,
}) {
  if (!run || !FAILED_RUN_CONCLUSIONS.has(run.conclusion)) return "run did not fail";
  const version = parseVersionTag(run.head_branch);
  if (!version) return `ref ${run.head_branch} is not a release tag`;
  if (!(run.run_attempt < maxAttempts)) return `attempt ${run.run_attempt} of ${maxAttempts} used`;
  const ageHours = (now - Date.parse(run.created_at)) / HOUR_MS;
  if (!(ageHours >= 0 && ageHours < maxAgeHours)) {
    return `first attempt is ${Number.isFinite(ageHours) ? `${ageHours.toFixed(1)}h` : "of unknown age"} old (limit ${maxAgeHours}h)`;
  }
  const published = parseVersionTag(latestReleaseTag);
  if (published && compareVersions(version, published) <= 0) {
    return `already superseded by published ${latestReleaseTag}`;
  }
  return null;
}

/** 完整判定：运行级保护通过后，要求每个未成功的任务都是「没拿到构建机」。 */
export function classifyRun({
  run,
  jobs,
  annotationsByJob = {},
  latestReleaseTag = null,
  now,
  maxAttempts = DEFAULT_MAX_ATTEMPTS,
  maxAgeHours = DEFAULT_MAX_AGE_HOURS,
}) {
  const blocked = runLevelVerdict({ run, latestReleaseTag, now, maxAttempts, maxAgeHours });
  if (blocked) return { rerun: false, reason: blocked };

  const stuck = [];
  for (const job of jobs) {
    if (SETTLED_JOB_CONCLUSIONS.has(job.conclusion)) continue;
    if (!isNeverAcquiredJob(job, annotationsByJob[job.id])) {
      return { rerun: false, reason: `${job.name} did not fail for lack of a runner` };
    }
    stuck.push(job.name);
  }
  if (stuck.length === 0) return { rerun: false, reason: "no unfinished jobs" };
  return { rerun: true, reason: `no hosted runner was acquired for: ${stuck.join(", ")}` };
}

/**
 * 巡检一次：对工作流最近已结束的运行逐个判定，最多重排一个。
 * 一次只重排一个，是为了让被重排的运行先回到队列，下一轮巡检再按它的结果决定。
 */
export async function runWatchdog({
  api,
  workflow = DEFAULT_WORKFLOW,
  maxAttempts = DEFAULT_MAX_ATTEMPTS,
  maxAgeHours = DEFAULT_MAX_AGE_HOURS,
  dryRun = false,
  now = Date.now(),
  log = () => {},
}) {
  const rerun = [];
  const runs = await api.listCompletedRuns(workflow);
  const candidates = runs.filter((run) => {
    const conclusion = FAILED_RUN_CONCLUSIONS.has(run.conclusion);
    return conclusion && parseVersionTag(run.head_branch);
  });
  if (candidates.length === 0) return rerun;

  let latestReleaseTag;
  try {
    latestReleaseTag = await api.latestReleaseTag();
  } catch (error) {
    log(`sweep aborted: published release unknown (${error.message})`);
    return rerun;
  }

  for (const run of candidates) {
    const blocked = runLevelVerdict({ run, latestReleaseTag, now, maxAttempts, maxAgeHours });
    let decision = blocked ? { rerun: false, reason: blocked } : null;
    if (!decision) {
      const jobs = await api.listJobs(run.id);
      const annotationsByJob = {};
      let readable = true;
      for (const job of jobs) {
        if (SETTLED_JOB_CONCLUSIONS.has(job.conclusion)) continue;
        try {
          annotationsByJob[job.id] = await api.listAnnotations(job.id);
        } catch {
          readable = false;
          break;
        }
      }
      decision = readable
        ? classifyRun({ run, jobs, annotationsByJob, latestReleaseTag, now, maxAttempts, maxAgeHours })
        : { rerun: false, reason: "job annotations unreadable" };
    }

    const attempt = decision.rerun ? "re-run failed jobs" : "left alone";
    log(`run ${run.id} (${run.head_branch}, attempt ${run.run_attempt}) ${attempt}: ${decision.reason}`);
    if (!decision.rerun) continue;
    if (!dryRun) await api.rerunFailedJobs(run.id);
    rerun.push(run.id);
    break;
  }
  return rerun;
}

export function createApi({ token, repo, fetchImpl = fetch }) {
  const request = async (method, pathname) => {
    const headers = {
      accept: "application/vnd.github+json",
      "user-agent": "ipaste-release-runner-watchdog",
      "x-github-api-version": "2022-11-28",
    };
    if (token) headers.authorization = `Bearer ${token}`;
    const response = await fetchImpl(`https://api.github.com/repos/${repo}${pathname}`, { method, headers });
    if (!response.ok) {
      const error = new Error(`${method} ${pathname} -> HTTP ${response.status}`);
      error.status = response.status;
      throw error;
    }
    return response.status === 204 ? null : response.json();
  };

  return {
    listCompletedRuns: async (workflow) =>
      (await request("GET", `/actions/workflows/${workflow}/runs?status=completed&per_page=30`)).workflow_runs,
    listJobs: async (runId) => (await request("GET", `/actions/runs/${runId}/jobs?per_page=100`)).jobs,
    listAnnotations: async (jobId) =>
      (await request("GET", `/check-runs/${jobId}/annotations`)).map((annotation) => annotation.message),
    latestReleaseTag: async () => {
      try {
        return (await request("GET", "/releases/latest")).tag_name;
      } catch (error) {
        // 还没有任何正式发布是正常情况；其他错误向上抛，由巡检决定是否中止
        if (error.status === 404) return null;
        throw error;
      }
    },
    rerunFailedJobs: (runId) => request("POST", `/actions/runs/${runId}/rerun-failed-jobs`),
  };
}

function parseArgs(argv) {
  const options = { dryRun: false, workflow: DEFAULT_WORKFLOW, maxAttempts: DEFAULT_MAX_ATTEMPTS, maxAgeHours: DEFAULT_MAX_AGE_HOURS };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const value = () => {
      const next = argv[index + 1];
      if (next === undefined) throw new Error(`${arg} needs a value`);
      index += 1;
      return next;
    };
    if (arg === "--dry-run") options.dryRun = true;
    else if (arg === "--workflow") options.workflow = value();
    else if (arg === "--max-attempts") options.maxAttempts = Number(value());
    else if (arg === "--max-age-hours") options.maxAgeHours = Number(value());
    else throw new Error(`unknown argument ${arg}`);
  }
  for (const [name, limit] of [["--max-attempts", options.maxAttempts], ["--max-age-hours", options.maxAgeHours]]) {
    if (!Number.isFinite(limit) || limit <= 0) throw new Error(`${name} must be a positive number`);
  }
  return options;
}

async function main(argv) {
  const repo = process.env.GH_REPO;
  if (!repo) throw new Error("GH_REPO (<owner/repo>) is required");
  const options = parseArgs(argv);
  const rerun = await runWatchdog({
    api: createApi({ token: process.env.GH_TOKEN || null, repo }),
    workflow: options.workflow,
    maxAttempts: options.maxAttempts,
    maxAgeHours: options.maxAgeHours,
    dryRun: options.dryRun,
    log: (line) => console.log(line),
  });
  if (rerun.length > 0) console.log(options.dryRun ? "dry run: nothing was re-run" : `re-run requested for run ${rerun[0]}`);
  else console.log("nothing to re-run");
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  main(process.argv.slice(2)).catch((error) => {
    // GitHub 侧的瞬时错误（限流、5xx）下一次巡检自然会重试，不让定时任务反复报失败
    console.error(`[release-runner-watchdog] ${error.message}`);
    process.exitCode = typeof error.status === "number" ? 0 : 1;
  });
}
