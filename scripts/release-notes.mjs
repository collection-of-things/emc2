import assert from "node:assert/strict";
import { readFileSync, readdirSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// Headings and HTML comments alone are not notes; require a list entry.
const hasEntry = (notes) => /^[-*] \S/m.test(notes.replace(/<!--[\s\S]*?-->/g, ""));
const categories = ["Added", "Changed", "Fixed", "Security", "Documentation"];

function sectionBounds(lines, heading) {
  const start = lines.findIndex((line) => heading.test(line));
  if (start < 0) return [start, lines.length];
  const end = lines.findIndex((line, index) => index > start && line.startsWith("## "));
  return [start, end < 0 ? lines.length : end];
}

const unreleasedHeading = /^## Unreleased\s*$/;

function versionHeading(version) {
  assert.match(version, /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/, `Invalid stable version: ${version}`);
  return new RegExp(`^## ${version.replace(/\./g, "\\.")}(?:\\s|$)`);
}

function section(lines, heading) {
  const [start, end] = sectionBounds(lines, heading);
  return start < 0 ? "" : lines.slice(start + 1, end).join("\n").trim();
}

function readFragments(directory) {
  let entries;
  try {
    entries = readdirSync(directory, { withFileTypes: true });
  } catch (error) {
    if (error.code === "ENOENT") return [];
    throw error;
  }
  return entries
    .filter((entry) => entry.name.endsWith(".md") && entry.name !== "README.md")
    .sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0)
    .map((entry) => {
      const { name } = entry;
      const suffix = /^[a-z0-9]+(?:-[a-z0-9]+)*\.([a-z]+)\.md$/.exec(name)?.[1];
      const category = categories.find((group) => group.toLowerCase() === suffix);
      assert.ok(entry.isFile() && category, `Invalid changelog fragment file: ${name}`);
      const path = join(directory, name);
      const body = readFileSync(path, "utf8").trim();
      assert.ok(/^[^\r\n]+$/.test(body) && !/^(?:#{1,6}(?:\s|$)|[-*+] |\d+\. )/.test(body) && hasEntry(`- ${body}`),
        `Changelog fragment must be one line of entry text: ${name}`);
      return { path, category, body };
    });
}

function pendingNotes(unreleased, fragments) {
  if (fragments.length === 0) return unreleased;
  const groups = new Map(categories.map((category) => [category, []]));
  const other = [];
  for (const block of unreleased.split(/(?=^### )/m).map((block) => block.trim()).filter(Boolean)) {
    const heading = /^### ([^\n]+)(?:\n|$)/.exec(block);
    const entries = groups.get(heading?.[1]?.trim());
    if (entries) {
      const body = block.slice(heading[0].length).trim();
      if (body) entries.push(body);
    } else {
      other.push(block);
    }
  }
  for (const { category, body } of fragments) groups.get(category).push(`- ${body}`);
  for (const [category, entries] of groups) {
    if (entries.length) other.push(`### ${category}\n\n${entries.join("\n")}`);
  }
  return other.join("\n\n");
}

export function releaseNotes(changelog, version, { allowUnreleased = false, fragmentDirectory } = {}) {
  const lines = changelog.replace(/\r\n/g, "\n").split("\n");
  let notes = section(lines, versionHeading(version));
  if (!hasEntry(notes)) {
    const fragments = fragmentDirectory ? readFragments(fragmentDirectory) : [];
    if (allowUnreleased || fragments.length)
      notes = pendingNotes(section(lines, unreleasedHeading), fragments);
  }
  assert.ok(hasEntry(notes), `CHANGELOG.md and changes/ have no release notes for ${version}`);
  return `${notes}\n`;
}

function collect(version) {
  const heading = versionHeading(version);
  const changelog = readFileSync("CHANGELOG.md", "utf8");
  const eol = changelog.includes("\r\n") ? "\r\n" : "\n";
  const lines = changelog.split(/\r?\n/);
  assert.ok(sectionBounds(lines, heading)[0] < 0, `CHANGELOG.md already has a section for ${version}`);
  const fragments = readFragments("changes");
  const notes = pendingNotes(section(lines, unreleasedHeading), fragments);
  assert.ok(hasEntry(notes), `CHANGELOG.md and changes/ have no release notes for ${version}`);

  const [start, end] = sectionBounds(lines, unreleasedHeading);
  const firstSection = lines.findIndex((line) => line.startsWith("## "));
  const insert = start >= 0 ? start : firstSection < 0 ? lines.length : firstSection;
  const before = lines.slice(0, insert).join("\n").trimEnd();
  const after = lines.slice(start >= 0 ? end : insert).join("\n");
  const date = new Date().toISOString().slice(0, 10);
  const release = `## Unreleased\n\n## ${version} - ${date}\n\n${notes}`;
  const updated = [before, release, after].filter(Boolean).join("\n\n").trimEnd() + "\n";
  writeFileSync("CHANGELOG.md", updated.replaceAll("\n", eol));
  for (const { path } of fragments) unlinkSync(path);
}

if (import.meta.main) {
  const [version, ...flags] = process.argv.slice(2);
  if (version === "--collect") {
    assert.equal(flags.length, 1, "Usage: node scripts/release-notes.mjs --collect X.Y.Z");
    collect(flags[0]);
  } else {
    process.stdout.write(releaseNotes(readFileSync("CHANGELOG.md", "utf8"), version ?? "", {
      allowUnreleased: flags.includes("--allow-unreleased"),
      fragmentDirectory: "changes",
    }));
  }
}
