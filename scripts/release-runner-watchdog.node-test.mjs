import assert from "node:assert/strict";
import test from "node:test";

import {
  NOT_ACQUIRED_MARKER,
  classifyRun,
  compareVersions,
  isNeverAcquiredJob,
  parseVersionTag,
  runLevelVerdict,
  runWatchdog,
} from "./release-runner-watchdog.mjs";

const NOW = Date.parse("2026-12-25T20:00:00Z");
// GitHub 调度器取消拿不到构建机的任务时写入的注释原文。
const NOT_ACQUIRED = `The job was ${NOT_ACQUIRED_MARKER} of type hosted even after multiple attempts`;

function succeeded(id, name) {
  return {
    id,
    name,
    conclusion: "success",
    runner_id: 1000001602,
    runner_name: "GitHub Actions 1000001602",
    steps: [{ name: "Set up job", conclusion: "success" }],
  };
}

// 真实形态（Run 51794848720 attempt 2）：排队 15 分钟后被取消，runner_id=0，没有任何步骤。
function neverAcquired(id, name) {
  return { id, name, conclusion: "cancelled", runner_id: 0, runner_name: "", steps: [] };
}

function stuckRun(overrides = {}) {
  return {
    id: 51794848720,
    head_branch: "v1.14.4",
    conclusion: "failure",
    run_attempt: 2,
    created_at: "2026-12-25T13:48:00Z",
    ...overrides,
  };
}

function stuckRelease(overrides = {}) {
  return {
    run: stuckRun(),
    jobs: [
      succeeded(10, "Release Windows x64"),
      neverAcquired(11, "Release macOS Intel"),
      neverAcquired(12, "Release macOS Apple Silicon"),
      { id: 13, name: "Finalize release", conclusion: "skipped", runner_id: null, steps: [] },
    ],
    annotationsByJob: { 11: [NOT_ACQUIRED], 12: [NOT_ACQUIRED] },
    latestReleaseTag: "iPaste-v1.14.3",
    now: NOW,
    maxAttempts: 24,
    maxAgeHours: 24,
    ...overrides,
  };
}

function fakeApi(overrides = {}) {
  const calls = { runs: [], jobs: [], annotations: [], reruns: [], latest: 0 };
  const api = {
    async listCompletedRuns(workflow) {
      calls.runs.push(workflow);
      return overrides.runs ?? [stuckRun()];
    },
    async listJobs(runId) {
      calls.jobs.push(runId);
      return overrides.jobs ?? stuckRelease().jobs;
    },
    async listAnnotations(jobId) {
      calls.annotations.push(jobId);
      const messages = overrides.annotations?.[jobId];
      if (messages instanceof Error) throw messages;
      return messages ?? [NOT_ACQUIRED];
    },
    async latestReleaseTag() {
      calls.latest += 1;
      if (overrides.latest instanceof Error) throw overrides.latest;
      return overrides.latest ?? "iPaste-v1.14.3";
    },
    async rerunFailedJobs(runId) {
      calls.reruns.push(runId);
    },
  };
  return { api, calls };
}

const silent = () => {};

test("never-acquired job is recognised only with all three signals", () => {
  const messages = [NOT_ACQUIRED];
  assert.equal(isNeverAcquiredJob(neverAcquired(11, "Release macOS Intel"), messages), true);
  assert.equal(isNeverAcquiredJob(neverAcquired(11, "Release macOS Intel"), []), false);
  assert.equal(isNeverAcquiredJob(succeeded(11, "Release Windows x64"), messages), false);
  assert.equal(
    isNeverAcquiredJob(
      { ...neverAcquired(11, "x"), runner_id: 1000001602, runner_name: "GitHub Actions 1000001602" },
      messages,
    ),
    false,
  );
  assert.equal(
    isNeverAcquiredJob({ ...neverAcquired(11, "x"), steps: [{ name: "Set up job", conclusion: "cancelled" }] }, messages),
    false,
  );
  assert.equal(isNeverAcquiredJob(undefined, messages), false);
  assert.equal(isNeverAcquiredJob(neverAcquired(11, "x"), undefined), false);
});

test("version tags parse with and without a release-name prefix", () => {
  assert.deepEqual(parseVersionTag("v1.14.4"), [1, 14, 4]);
  assert.deepEqual(parseVersionTag("iPaste-v1.14.3"), [1, 14, 3]);
  assert.equal(parseVersionTag("gpui-migration"), null);
  assert.equal(parseVersionTag("iPaste-gpui-v1.0.0"), null);
  assert.equal(parseVersionTag(undefined), null);
  assert.ok(compareVersions([1, 14, 4], [1, 14, 3]) > 0);
  assert.ok(compareVersions([1, 9, 0], [1, 10, 0]) < 0);
  assert.equal(compareVersions([1, 14, 4], [1, 14, 4]), 0);
});

test("reruns when every unfinished job never got a hosted runner", () => {
  const decision = classifyRun(stuckRelease());
  assert.equal(decision.rerun, true);
  assert.match(decision.reason, /Release macOS Intel, Release macOS Apple Silicon/);
});

test("reruns when only one job is stuck after an earlier attempt succeeded", () => {
  const base = stuckRelease();
  const decision = classifyRun(
    stuckRelease({
      run: stuckRun({ run_attempt: 3 }),
      jobs: [succeeded(10, "Release Windows x64"), succeeded(11, "Release macOS Intel"), neverAcquired(12, "Release macOS Apple Silicon")],
      annotationsByJob: { 12: [NOT_ACQUIRED] },
    }),
  );
  assert.equal(base.jobs.length, 4);
  assert.equal(decision.rerun, true);
});

test("never reruns a real failure", () => {
  const decision = classifyRun(
    stuckRelease({
      jobs: [
        { ...succeeded(10, "Release Windows x64"), conclusion: "failure", steps: [{ name: "Build native GPUI release binary", conclusion: "failure" }] },
        neverAcquired(11, "Release macOS Intel"),
      ],
      annotationsByJob: { 10: ["Process completed with exit code 101"], 11: [NOT_ACQUIRED] },
    }),
  );
  assert.equal(decision.rerun, false);
  assert.match(decision.reason, /Release Windows x64/);
});

test("never reruns a run a person cancelled", () => {
  const decision = classifyRun(
    stuckRelease({
      run: stuckRun({ conclusion: "cancelled" }),
      jobs: [
        { ...neverAcquired(11, "Release macOS Intel"), runner_id: 1000001602, runner_name: "GitHub Actions 1000001602", steps: [{ name: "Build native GPUI release binary", conclusion: "cancelled" }] },
      ],
      annotationsByJob: { 11: ["The operation was canceled."] },
    }),
  );
  assert.equal(decision.rerun, false);
  assert.match(decision.reason, /did not fail for lack of a runner/);
});

test("fails closed when the reason cannot be confirmed", () => {
  // 注释读不到：宁可留给维护者，也不自动重试
  assert.equal(classifyRun(stuckRelease({ annotationsByJob: { 11: [NOT_ACQUIRED] } })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ jobs: [succeeded(10, "Release Windows x64")] })).rerun, false);
});

test("respects the attempt budget and the age window", () => {
  assert.equal(classifyRun(stuckRelease({ maxAttempts: 2 })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ maxAttempts: 3 })).rerun, true);
  assert.equal(classifyRun(stuckRelease({ maxAgeHours: 6 })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ maxAgeHours: 7 })).rerun, true);
  // created_at 无法解析时不重跑
  assert.equal(classifyRun(stuckRelease({ run: stuckRun({ created_at: "not a date" }) })).rerun, false);
});

test("never republishes a release a newer version has already superseded", () => {
  assert.equal(classifyRun(stuckRelease({ latestReleaseTag: "iPaste-v1.14.5" })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ latestReleaseTag: "iPaste-v1.14.4" })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ latestReleaseTag: "iPaste-v1.15.0" })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ latestReleaseTag: null })).rerun, true);
});

test("ignores runs that did not fail or are not cut from a release tag", () => {
  assert.equal(classifyRun(stuckRelease({ run: stuckRun({ conclusion: "success" }) })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ run: stuckRun({ conclusion: "in_progress" }) })).rerun, false);
  assert.equal(classifyRun(stuckRelease({ run: stuckRun({ head_branch: "gpui-migration" }) })).rerun, false);
  assert.equal(runLevelVerdict({ run: null }), "run did not fail");
});

test("runWatchdog re-runs exactly one stuck release per sweep and only reads what it needs", async () => {
  const { api, calls } = fakeApi();
  const lines = [];
  const rerun = await runWatchdog({ api, now: NOW, log: (line) => lines.push(line) });

  assert.deepEqual(rerun, [51794848720]);
  assert.deepEqual(calls.reruns, [51794848720]);
  assert.deepEqual(calls.runs, ["release.yml"]);
  assert.deepEqual(calls.jobs, [51794848720]);
  assert.deepEqual(calls.annotations, [11, 12]);
  assert.equal(lines.length, 1);
});

test("runWatchdog dry run decides but never posts", async () => {
  const { api, calls } = fakeApi();
  const rerun = await runWatchdog({ api, now: NOW, dryRun: true, log: silent });
  assert.deepEqual(rerun, [51794848720]);
  assert.deepEqual(calls.reruns, []);
});

test("runWatchdog skips run-level exclusions before reading any job detail", async () => {
  const { api, calls } = fakeApi({ latest: "iPaste-v1.14.5" });
  const rerun = await runWatchdog({ api, now: NOW, log: silent });
  assert.deepEqual(rerun, []);
  assert.deepEqual(calls.jobs, []);
  assert.deepEqual(calls.annotations, []);
  assert.deepEqual(calls.reruns, []);
});

test("runWatchdog does not touch runs that are healthy or not release tags", async () => {
  const { api, calls } = fakeApi({
    runs: [stuckRun({ id: 1, conclusion: "success" }), stuckRun({ id: 2, head_branch: "gpui-migration" })],
  });
  const rerun = await runWatchdog({ api, now: NOW, log: silent });
  assert.deepEqual(rerun, []);
  assert.equal(calls.latest, 0, "没有候选运行时不必查询发布状态");
  assert.deepEqual(calls.jobs, []);
});

test("runWatchdog stops without re-running when annotations are unreadable", async () => {
  const { api, calls } = fakeApi({ annotations: { 11: new Error("HTTP 403"), 12: [NOT_ACQUIRED] } });
  const lines = [];
  const rerun = await runWatchdog({ api, now: NOW, log: (line) => lines.push(line) });
  assert.deepEqual(rerun, []);
  assert.deepEqual(calls.reruns, []);
  assert.equal(lines.length, 1);
  assert.match(lines[0], /annotations unreadable/);
});

test("runWatchdog aborts the sweep when the published release cannot be determined", async () => {
  const { api, calls } = fakeApi({ latest: new Error("HTTP 500") });
  const rerun = await runWatchdog({ api, now: NOW, log: silent });
  assert.deepEqual(rerun, []);
  assert.deepEqual(calls.jobs, [], "无法确认是否被更新版本取代时不得继续");
  assert.deepEqual(calls.reruns, []);
});
