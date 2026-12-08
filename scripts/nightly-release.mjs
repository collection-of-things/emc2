import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { nextReleaseVersion, nightlyVersionPattern } from "./release-version.mjs";

const minimumGap = 6 * 60 * 60 * 1000;

export function latestNightly(releases) {
  let latest;
  for (const { tag_name: tag, published_at: published } of releases) {
    if (typeof tag !== "string" || !tag.startsWith("v") || !nightlyVersionPattern.test(tag.slice(1))) continue;
    const time = Date.parse(published);
    assert.ok(Number.isFinite(time), "Nightly release has no publication date");
    if (!latest || time > latest.time) latest = { tag, time };
  }
  return latest;
}

export function shouldBypassCooldown(eventName) {
  return eventName === "workflow_dispatch";
}

export function nightlyDue(last, sha, now, git, { bypassCooldown = false } = {}) {
  if (!last) return true;
  if (!bypassCooldown && now - last.time < minimumGap) return false;
  return git.resolve(last.tag) !== sha && git.isAncestor(last.tag, sha);
}

export function mergedReleaseTags(cwd) {
  return execFileSync("git", ["tag", "--list", "v[0-9]*", "--merged", "HEAD"], { cwd, encoding: "utf8" })
    .trim().split(/\s+/).filter(Boolean);
}

export function nightlyVersion(current, tags, now, runNumber) {
  const date = new Date(now).toISOString().slice(0, 10).replaceAll("-", "");
  const version = `${nextReleaseVersion(current, tags)}-nightly.${date}.${runNumber}`;
  assert.match(version, nightlyVersionPattern, "Invalid nightly version");
  return version;
}

if (import.meta.main) {
  const { GITHUB_EVENT_NAME, GITHUB_REF, GITHUB_SHA, GITHUB_RUN_NUMBER, GITHUB_REPOSITORY, GITHUB_OUTPUT } = process.env;
  assert.equal(GITHUB_REF, "refs/heads/main", "Nightlies must be built from main");
  const run = (command, args) => execFileSync(command, args, { encoding: "utf8" }).trim();
  const git = {
    resolve: (ref) => run("git", ["rev-parse", "--verify", `${ref === "HEAD" ? ref : `refs/tags/${ref}`}^{commit}`]),
    isAncestor: (tag, sha) => {
      const result = spawnSync("git", ["merge-base", "--is-ancestor", `refs/tags/${tag}`, sha], { stdio: "inherit" });
      if (result.error) throw result.error;
      assert.ok(result.status === 0 || result.status === 1, "Could not compare the nightly tag with main");
      return result.status === 0;
    },
  };
  assert.equal(git.resolve("HEAD"), GITHUB_SHA);
  const releases = run("gh", ["api", "--paginate", `repos/${GITHUB_REPOSITORY}/releases?per_page=100`, "--jq",
    ".[] | select(.draft == false and .prerelease == true) | {tag_name, published_at}"]);
  const last = latestNightly(releases ? releases.split("\n").map(line => JSON.parse(line)) : []);
  const now = Date.now();
  const bypassCooldown = shouldBypassCooldown(GITHUB_EVENT_NAME);
  const due = nightlyDue(last, GITHUB_SHA, now, git, { bypassCooldown });
  if (process.argv.includes("--verify")) {
    assert.ok(due, "Another nightly was published after this run's checks; not publishing this one.");
  } else if (due) {
    const { version } = JSON.parse(readFileSync("package.json", "utf8"));
    appendFileSync(GITHUB_OUTPUT, `version=${nightlyVersion(version, mergedReleaseTags(), now, GITHUB_RUN_NUMBER)}\n`);
  } else {
    console.log(bypassCooldown
      ? "No new commits since the last nightly."
      : "No new commits since the last nightly, or the six-hour gap has not elapsed.");
  }
}
