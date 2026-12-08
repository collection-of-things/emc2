import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { latestNightly, mergedReleaseTags, nightlyDue, nightlyVersion, shouldBypassCooldown } from "./nightly-release.mjs";
import { releaseAssetNames } from "./prepare-release-assets.mjs";
import { ciVersion } from "./set-build-version.mjs";

const previous = {
  tag_name: "v0.1.7-nightly.20261203.6",
  published_at: "2026-12-03T19:00:00Z",
};
const sha = "a".repeat(40);
const now = Date.parse("2026-12-04T01:00:00Z");

test("the gate uses publication time, ignores the old rolling release and requires an advancing commit", () => {
  const last = latestNightly([
    { tag_name: "v0.1.7", published_at: "2026-12-03T20:00:00Z" },
    { tag_name: "nightly", published_at: "2026-12-03T21:00:00Z" },
    previous,
    { tag_name: "v0.1.7-nightly.20261203.5", published_at: "2026-12-03T17:00:00Z" },
  ]);
  assert.deepEqual(last, { tag: previous.tag_name, time: now - 6 * 60 * 60 * 1000 });
  const git = {
    resolve: (tag) => { assert.equal(tag, last.tag); return "b".repeat(40); },
    isAncestor: (tag, commit) => { assert.deepEqual([tag, commit], [last.tag, sha]); return true; },
  };
  assert.equal(nightlyDue(undefined, sha, now, {}), true);
  assert.equal(nightlyDue(last, sha, now - 1, {}), false);
  assert.equal(nightlyDue(last, sha, now, git), true);
  assert.equal(nightlyDue(last, sha, now, { resolve: () => sha }), false);
  assert.equal(nightlyDue(last, sha, now, { ...git, isAncestor: () => false }), false);
});

test("the version follows stable, shares updater manifests and is stamped only for the matching run", () => {
  const version = nightlyVersion("0.1.5", ["v0.1.7", previous.tag_name], now, "8");
  assert.equal(version, "0.1.8-nightly.20261204.8");
  const env = { EMC2_NIGHTLY_VERSION: version, EMC2_BUILD_REF: sha, GITHUB_RUN_NUMBER: "8" };
  assert.equal(ciVersion("0.1.5", env), version);
  assert.throws(() => ciVersion("0.1.5", { ...env, GITHUB_RUN_NUMBER: "9" }), /match this run/);
  assert.throws(() => ciVersion("0.1.5", { ...env, EMC2_BUILD_REF: "refs/heads/main" }), /commit SHA/);
  assert.deepEqual(releaseAssetNames(version), releaseAssetNames("0.1.8").map(name => name.replace("0.1.8", version)));
});

test("the version counts only stable tags in the built commit's history", (t) => {
  const dir = mkdtempSync(path.join(tmpdir(), "emc2-nightly-tags-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args], { cwd: dir, encoding: "utf8" });
  git("init", "-q");
  git("commit", "-q", "--allow-empty", "-m", "older");
  git("tag", "v0.1.7");
  git("commit", "-q", "--allow-empty", "-m", "newer");
  git("tag", "v0.1.8");
  git("checkout", "-q", "HEAD~1");
  const tags = mergedReleaseTags(dir);
  assert.deepEqual(tags, ["v0.1.7"]);
  assert.equal(nightlyVersion("0.1.5", tags, now, "8"), "0.1.8-nightly.20261204.8");
});

test("manual workflow_dispatch bypasses the six-hour cooldown while still requiring an advancing commit", () => {
  const last = { tag: previous.tag_name, time: now - 6 * 60 * 60 * 1000 };
  const git = {
    resolve: (tag) => { assert.equal(tag, last.tag); return "b".repeat(40); },
    isAncestor: (tag, commit) => { assert.deepEqual([tag, commit], [last.tag, sha]); return true; },
  };
  assert.equal(shouldBypassCooldown("workflow_dispatch"), true);
  assert.equal(shouldBypassCooldown("schedule"), false);
  assert.equal(shouldBypassCooldown("push"), false);
  assert.equal(shouldBypassCooldown(undefined), false);

  assert.equal(nightlyDue(last, sha, now - 1, git), false);
  assert.equal(nightlyDue(last, sha, now - 1, git, { bypassCooldown: false }), false);
  assert.equal(nightlyDue(last, sha, now - 1, git, { bypassCooldown: true }), true);
  assert.equal(nightlyDue(last, sha, now - 1, { resolve: () => sha }, { bypassCooldown: true }), false);
  assert.equal(nightlyDue(last, sha, now - 1, { ...git, isAncestor: () => false }, { bypassCooldown: true }), false);
});

test("the CLI enforces the cooldown for schedule runs and bypasses it for workflow_dispatch", (t) => {
  if (process.platform === "win32") return;
  const dir = mkdtempSync(path.join(tmpdir(), "emc2-nightly-cli-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const binDir = path.join(dir, "bin");
  mkdirSync(binDir);
  const script = fileURLToPath(new URL("./nightly-release.mjs", import.meta.url));
  const git = (...args) => execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args], { cwd: dir, encoding: "utf8" }).trim();

  git("init", "-q", "-b", "main");
  writeFileSync(path.join(dir, "package.json"), JSON.stringify({ version: "0.1.7" }));
  git("add", "package.json");
  git("commit", "-q", "-m", "base");
  git("tag", "v0.1.7");
  git("tag", previous.tag_name);
  const taggedSha = git("rev-parse", "HEAD");
  git("commit", "-q", "--allow-empty", "-m", "newer");
  const headSha = git("rev-parse", "HEAD");

  const recentPublishedAt = new Date(Date.now() - 5 * 60 * 1000).toISOString();
  const ghPath = path.join(binDir, "gh");
  writeFileSync(ghPath, `#!/usr/bin/env bash\nprintf '%s\\n' '${JSON.stringify({ tag_name: previous.tag_name, published_at: recentPublishedAt })}'\n`);
  chmodSync(ghPath, 0o755);

  const runCli = (eventName, shaToCheck, extraArgs = []) => {
    const outputFile = path.join(dir, `output-${eventName}-${Math.random().toString(36).slice(2)}`);
    writeFileSync(outputFile, "");
    const result = spawnSync(process.execPath, [script, ...extraArgs], {
      cwd: dir,
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${binDir}:${process.env.PATH}`,
        GITHUB_EVENT_NAME: eventName,
        GITHUB_REF: "refs/heads/main",
        GITHUB_SHA: shaToCheck,
        GITHUB_RUN_NUMBER: "42",
        GITHUB_REPOSITORY: "example/emc2",
        GITHUB_OUTPUT: outputFile,
      },
    });
    return { ...result, output: readFileSync(outputFile, "utf8") };
  };

  // Scheduled run inside the 6-hour cooldown is skipped and fails --verify.
  const scheduled = runCli("schedule", headSha);
  assert.equal(scheduled.status, 0, scheduled.stderr);
  assert.equal(scheduled.output, "");
  assert.match(scheduled.stdout, /six-hour gap has not elapsed/);
  const scheduledVerify = runCli("schedule", headSha, ["--verify"]);
  assert.notEqual(scheduledVerify.status, 0);

  // Manual workflow_dispatch inside the 6-hour cooldown succeeds when main has new commits.
  const manual = runCli("workflow_dispatch", headSha);
  assert.equal(manual.status, 0, manual.stderr);
  assert.match(manual.output, /^version=0\.1\.8-nightly\.\d{8}\.42\n$/);
  const manualVerify = runCli("workflow_dispatch", headSha, ["--verify"]);
  assert.equal(manualVerify.status, 0, manualVerify.stderr);

  // Manual workflow_dispatch still skips when HEAD has no new commits past the last nightly tag.
  git("reset", "--hard", "-q", taggedSha);
  const manualNoCommits = runCli("workflow_dispatch", taggedSha);
  assert.equal(manualNoCommits.status, 0, manualNoCommits.stderr);
  assert.equal(manualNoCommits.output, "");
  assert.match(manualNoCommits.stdout, /No new commits since the last nightly\./);
  assert.doesNotMatch(manualNoCommits.stdout, /six-hour gap/);
  const manualNoCommitsVerify = runCli("workflow_dispatch", taggedSha, ["--verify"]);
  assert.notEqual(manualNoCommitsVerify.status, 0);
});
