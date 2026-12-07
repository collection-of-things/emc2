import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { releaseNotes } from "./release-notes.mjs";

const changelog = `# Changelog

## Unreleased

### Fixed

- Unreleased fix.

## 0.1.12 - 2026-01-02

### Fixed

- Twelve.

## 0.1.1 - 2026-01-01

### Added

- One.
`;

test("release notes use the exact CHANGELOG version section", () => {
  assert.equal(releaseNotes(changelog, "0.1.12"), "### Fixed\n\n- Twelve.\n");
  assert.equal(releaseNotes(changelog, "0.1.1"), "### Added\n\n- One.\n");
  assert.equal(releaseNotes(changelog.replace(/\n/g, "\r\n"), "0.1.1"), "### Added\n\n- One.\n");
});

test("manual releases require their section; push releases may use Unreleased", () => {
  assert.throws(() => releaseNotes(changelog, "0.1.13"), /no release notes for 0\.1\.13/);
  assert.equal(releaseNotes(changelog, "0.1.13", { allowUnreleased: true }), "### Fixed\n\n- Unreleased fix.\n");
  assert.equal(releaseNotes(changelog, "0.1.12", { allowUnreleased: true }), "### Fixed\n\n- Twelve.\n");
  const empty = changelog.replace("### Fixed\n\n- Unreleased fix.\n\n", "");
  assert.throws(() => releaseNotes(empty, "0.1.13", { allowUnreleased: true }), /no release notes/);
  assert.throws(() => releaseNotes(changelog.replace("- Twelve.", ""), "0.1.12"), /no release notes/);
  assert.throws(() => releaseNotes(changelog.replace("- Twelve.", "<!-- pending -->"), "0.1.12"), /no release notes/);
  assert.throws(() => releaseNotes(changelog.replace("- Twelve.", "Some prose without an entry."), "0.1.12"), /no release notes/);
  assert.equal(releaseNotes(changelog.replace("- Twelve.", ""), "0.1.12", { allowUnreleased: true }), "### Fixed\n\n- Unreleased fix.\n");
  for (const version of ["", "v0.1.12", "0.1", "01.1.12", "0.1.12-beta.1"]) assert.throws(() => releaseNotes(changelog, version), /Invalid stable version/);
});

test("every dated CHANGELOG section produces release notes", () => {
  const source = readFileSync(new URL("../CHANGELOG.md", import.meta.url), "utf8");
  const versions = [...source.matchAll(/^## (\d+\.\d+\.\d+) - \d{4}-\d{2}-\d{2}$/gm)].map((match) => match[1]);
  assert.ok(versions.length > 0);
  for (const version of versions) assert.match(releaseNotes(source, version), /^### /);
  const cli = execFileSync(process.execPath, ["scripts/release-notes.mjs", versions[0]], { cwd: new URL("..", import.meta.url), encoding: "utf8" });
  assert.equal(cli, releaseNotes(source, versions[0]));
});

function fixture(t, source = changelog) {
  const cwd = mkdtempSync(join(tmpdir(), "emc2-changelog-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const changes = join(cwd, "changes");
  mkdirSync(changes);
  const changelogPath = join(cwd, "CHANGELOG.md");
  writeFileSync(changelogPath, source);
  const add = (name, body) => writeFileSync(join(changes, name), body);
  add("README.md", "Fragment instructions.\n");
  const run = (...args) => spawnSync(process.execPath, [
    fileURLToPath(new URL("./release-notes.mjs", import.meta.url)), ...args,
  ], { cwd, encoding: "utf8" });
  return { add, changes, changelogPath, run };
}

test("manual and push release notes combine pending fragments and Unreleased without writing", (t) => {
  const { add, changes, changelogPath, run } = fixture(t);
  add("z-last.fixed.md", "Last fix.\n");
  add("a-first.fixed.md", "First fix.\n");
  add("new-feature.added.md", "New feature.");
  add("guide.documentation.md", "New guide.");
  const expected = `### Added

- New feature.

### Fixed

- Unreleased fix.
- First fix.
- Last fix.

### Documentation

- New guide.
`;
  for (const args of [["0.1.13"], ["0.1.13", "--allow-unreleased"]]) {
    const result = run(...args);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, expected);
  }
  assert.equal(run("0.1.12", "--allow-unreleased").stdout, "### Fixed\n\n- Twelve.\n");
  assert.equal(readFileSync(changelogPath, "utf8"), changelog);
  assert.equal(readdirSync(changes).length, 5);
});

test("collection writes a dated, grouped version, resets Unreleased and consumes only fragments", (t) => {
  const source = changelog.replace("### Fixed", "### Upgrade notes\n\nRead the guide first.\n\n### Fixed").replaceAll("\n", "\r\n");
  const { add, changes, changelogPath, run } = fixture(t, source);
  add("b-fix.fixed.md", "Second fix.");
  add("a-fix.fixed.md", "First fix.");
  add("policy.security.md", "New policy.");
  add("asset.txt", "Not a fragment.");
  const preview = run("0.1.13");
  assert.equal(preview.status, 0, preview.stderr);
  const result = run("--collect", "0.1.13");
  assert.equal(result.status, 0, result.stderr);

  const updated = readFileSync(changelogPath, "utf8");
  const datePattern = /^# Changelog\r\n\r\n## Unreleased\r\n\r\n## 0\.1\.13 - \d{4}-\d{2}-\d{2}\r\n\r\n/;
  assert.match(updated, datePattern);
  assert.equal(updated.slice(updated.indexOf("## 0.1.12")), source.slice(source.indexOf("## 0.1.12")));
  assert.equal(run("0.1.13").stdout, preview.stdout);
  assert.deepEqual(readdirSync(changes).sort(), ["README.md", "asset.txt"]);
});

test("fragments alone can release and collect without a legacy Unreleased section", (t) => {
  const source = "# Changelog\n\n## 0.1.1 - 2026-01-01\n\n### Added\n\n- One.\n";
  const { add, changelogPath, run } = fixture(t, source);
  add("one-change.changed.md", "One change.");
  assert.equal(run("0.1.2").stdout, "### Changed\n\n- One change.\n");
  const result = run("--collect", "0.1.2");
  assert.equal(result.status, 0, result.stderr);
  assert.match(readFileSync(changelogPath, "utf8"), /## Unreleased\n\n## 0\.1\.2 - /);
});

test("issue-number prefixes are accepted but Markdown headings are rejected", (t) => {
  const { add, run } = fixture(t);
  add("issue.fixed.md", "#123 no longer occurs.");
  const issue = run("0.1.13");
  assert.equal(issue.status, 0, issue.stderr);
  assert.match(issue.stdout, /^- #123 no longer occurs\.$/m);

  for (const heading of ["#", "### Fixed"]) {
    add("issue.fixed.md", heading);
    const invalid = run("0.1.13");
    assert.equal(invalid.status, 1);
    assert.match(invalid.stderr, /must be one line of entry text/);
  }
});

test("missing, invalid or duplicate notes fail before collection changes any files", (t) => {
  const source = "# Changelog\n\n## Unreleased\n\n## 0.1.1 - 2026-01-01\n\n### Added\n\n- One.\n";
  const { add, changes, changelogPath, run } = fixture(t, source);
  for (const args of [["0.1.2"], ["0.1.2", "--allow-unreleased"], ["--collect", "0.1.2"]]) {
    const result = run(...args);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /no release notes for 0\.1\.2/);
  }
  add("bad.fixed.md", "<!-- Not an entry. -->");
  const invalid = run("--collect", "0.1.2");
  assert.equal(invalid.status, 1);
  assert.match(invalid.stderr, /must be one line of entry text: bad\.fixed\.md/);
  const duplicate = run("--collect", "0.1.1");
  assert.equal(duplicate.status, 1);
  assert.match(duplicate.stderr, /already has a section for 0\.1\.1/);
  assert.equal(readFileSync(changelogPath, "utf8"), source);
  assert.deepEqual(readdirSync(changes).sort(), ["README.md", "bad.fixed.md"]);
});
