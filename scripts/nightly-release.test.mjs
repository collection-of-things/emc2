import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { latestNightly, mergedReleaseTags, nightlyDue, nightlyVersion } from "./nightly-release.mjs";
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
