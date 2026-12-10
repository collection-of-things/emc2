// Decides which CI jobs a pull request needs based on changed file paths.
// Fails open: unknown paths, root config changes, workflow changes, or --full
// run every job. Tested by scripts/ci-changes.test.mjs.
"use strict";

const ALL_GATES = [
  "typecheck",
  "test_scripts_desktop",
  "test_server",
  "test_ui",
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

const WINDOWS_TEST_PATHS = [
  /^legacy\/electron\/desktop\/mac-source-update(\.test)?\.ts$/,
  /^legacy\/electron\/server\/browser-access(\.test)?\.ts$/,
  /^scripts\/(auto-release-workflow|web-deploy|web-startup)(\.test)?\.mjs$/,
  /^\.github\/workflows\//,
  /^\.github\/actions\//,
  /^\.github\/scripts\//,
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

    // Legacy Electron UI tests (server/history-import.test.ts also imports UI helpers)
    if (/^legacy\/electron\/src\//.test(file) || file === "legacy/electron/index.html" || file === "legacy/electron/vite.config.ts") {
      gates.typecheck = true;
      gates.test_ui = true;
      gates.test_server = true;
      reasons.add("legacy/electron/src");
      continue;
    }

    // Legacy Electron server tests (UI integration tests start the real server and
    // desktop/main.ts imports server modules)
    if (/^legacy\/electron\/server\//.test(file)) {
      gates.typecheck = true;
      gates.test_server = true;
      gates.test_ui = true;
      gates.test_scripts_desktop = true;
      gates.test_rust_server = true;
      if (WINDOWS_TEST_PATHS.some((re) => re.test(file))) {
        gates.test_windows = true;
      }
      reasons.add("legacy/electron/server");
      continue;
    }

    // Legacy Electron desktop tests
    if (/^legacy\/electron\/desktop\//.test(file)) {
      gates.typecheck = true;
      gates.test_scripts_desktop = true;
      if (WINDOWS_TEST_PATHS.some((re) => re.test(file))) {
        gates.test_windows = true;
      }
      reasons.add("legacy/electron/desktop");
      continue;
    }

    // Scripts & release tooling
    if (/^scripts\//.test(file)) {
      gates.typecheck = true;
      gates.test_scripts_desktop = true;
      gates.test_windows = true;
      reasons.add("scripts");
      continue;
    }

    // Brand assets / website (tested by scripts/brand-icons, website-release, and GPUI Assets)
    if (/^(build|public\/brand|website)\//.test(file)) {
      gates.test_scripts_desktop = true;
      if (file.startsWith("public/brand/") || file.startsWith("build/")) {
        gates.test_gpui = true;
      }
      reasons.add(file.startsWith("website/") ? "website" : "brand/build");
      continue;
    }

    // Native Rust crates (GPUI desktop + Rust mail service):
    // scripts/auto-release-workflow.test.mjs & gpui-preview.test.mjs inspect Cargo.toml / preview-service,
    // and legacy/electron/src/compose-content.test.tsx reads desktop/gpui-prototype fixtures.
    if (/^desktop\/gpui-prototype\//.test(file)) {
      gates.test_gpui = true;
      gates.test_scripts_desktop = true;
      gates.test_windows = true;
      gates.test_ui = true;
      reasons.add("desktop/gpui-prototype");
      continue;
    }

    if (/^server-rs\//.test(file)) {
      gates.test_rust_server = true;
      gates.test_scripts_desktop = true;
      gates.test_windows = true;
      reasons.add("server-rs");
      continue;
    }

    // Shared types and policies affect typecheck + server + UI + desktop + Rust crates
    if (/^(shared|legacy\/electron\/shared)\//.test(file)) {
      gates.typecheck = true;
      gates.test_scripts_desktop = true;
      gates.test_server = true;
      gates.test_ui = true;
      gates.test_windows = true;
      gates.test_rust_server = true;
      gates.test_gpui = true;
      reasons.add("shared");
      continue;
    }

    // Anything else (package.json, package-lock.json, tsconfig.json, .github/*, unknown files):
    // fail open and run every gate.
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
