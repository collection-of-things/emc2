// Decides which CI jobs a pull request needs based on changed file paths.
// Fails open: unknown paths, root config changes, workflow changes, or --full
// run every job. Tested by scripts/ci-changes.test.mjs.
"use strict";

const ALL_GATES = [
  "test_scripts",
  "test_windows",
  "test_rust_server",
  "test_gpui",
];

const INERT = [
  /^docs\//,
  /^changes\//,
  /^\.github\/ISSUE_TEMPLATE\//,
  /^\.github\/PULL_REQUEST_TEMPLATE\.md$/,
  /^\.impeccable\//,
  /^[^/]+\.md$/,
  /^LICENSE$/,
];

function classifyChanges(files, { full = false } = {}) {
  const gates = Object.fromEntries(ALL_GATES.map((name) => [name, false]));
  if (full || !Array.isArray(files) || files.length === 0) {
    for (const name of ALL_GATES) gates[name] = true;
    return { gates, reason: full ? "full run requested" : "no file list (fail-open)" };
  }

  const normalized = files
    .map((f) => String(f).trim().replace(/\\/g, "/"))
    .filter(Boolean);

  if (normalized.length === 0) {
    for (const name of ALL_GATES) gates[name] = true;
    return { gates, reason: "empty diff (fail-open)" };
  }

  const reasons = new Set();

  for (const file of normalized) {
    if (file === "DESIGN.md" || file === ".impeccable/design.json") {
      gates.test_gpui = true;
      reasons.add("design-spec");
      continue;
    }

    if (INERT.some((re) => re.test(file))) {
      continue;
    }

    if (/^scripts\//.test(file)) {
      gates.test_scripts = true;
      gates.test_windows = true;
      reasons.add("scripts");
      continue;
    }

    if (/^(build|public\/brand|website)\//.test(file)) {
      gates.test_scripts = true;
      if (file.startsWith("public/brand/") || file.startsWith("build/")) {
        gates.test_gpui = true;
      }
      reasons.add(file.startsWith("website/") ? "website" : "brand/build");
      continue;
    }

    if (/^desktop\/gpui-prototype\//.test(file)) {
      gates.test_gpui = true;
      gates.test_scripts = true;
      gates.test_windows = true;
      reasons.add("desktop/gpui-prototype");
      continue;
    }

    if (/^server-rs\//.test(file)) {
      gates.test_rust_server = true;
      gates.test_scripts = true;
      gates.test_windows = true;
      reasons.add("server-rs");
      continue;
    }

    if (/^shared\//.test(file)) {
      for (const name of ALL_GATES) gates[name] = true;
      reasons.add("shared");
      continue;
    }

    for (const name of ALL_GATES) gates[name] = true;
    return { gates, reason: `unscoped or shared config change (${file})` };
  }

  return {
    gates,
    reason: reasons.size > 0 ? `matched ${[...reasons].sort().join(", ")}` : "docs/metadata only",
  };
}

if (require.main === module) {
  const args = process.argv.slice(2);
  const full = args.includes("--full");
  const files = args.filter((arg) => arg !== "--full");
  const { gates, reason } = classifyChanges(files, { full });
  for (const name of ALL_GATES) {
    process.stdout.write(`${name}=${gates[name]}\n`);
  }
  process.stdout.write(`reason=${reason}\n`);
}

module.exports = { ALL_GATES, classifyChanges };
