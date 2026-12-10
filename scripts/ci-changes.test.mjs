import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const scriptPath = fileURLToPath(new URL("../.github/scripts/ci-changes.cjs", import.meta.url));
const { ALL_GATES, classifyChanges } = require(scriptPath);

const allTrue = Object.fromEntries(ALL_GATES.map((g) => [g, true]));
const allFalse = Object.fromEntries(ALL_GATES.map((g) => [g, false]));

test("ci-changes fails open on --full, empty list, or unscoped root files", () => {
  assert.deepEqual(classifyChanges(["docs/KB.md"], { full: true }).gates, allTrue);
  assert.deepEqual(classifyChanges([]).gates, allTrue);
  assert.deepEqual(classifyChanges(["package.json"]).gates, allTrue);
  assert.deepEqual(classifyChanges([".github/workflows/ci.yml"]).gates, allTrue);
  assert.deepEqual(classifyChanges(["tsconfig.json"]).gates, allTrue);
});

test("ci-changes skips all suites for docs and changelog-only changes", () => {
  assert.deepEqual(
    classifyChanges(["README.md", "docs/development.md", "changes/foo.changed.md"]).gates,
    allFalse,
  );
});

test("ci-changes scopes UI-only changes to typecheck, UI, and server tests (cross-imported helpers)", () => {
  assert.deepEqual(
    classifyChanges(["legacy/electron/src/mail/MailList.tsx"]).gates,
    { ...allFalse, typecheck: true, test_ui: true, test_server: true },
  );
});

test("ci-changes scopes server-only changes to affected suites, plus Windows when needed", () => {
  assert.deepEqual(
    classifyChanges(["legacy/electron/server/sync.ts"]).gates,
    { ...allFalse, typecheck: true, test_server: true, test_ui: true, test_scripts_desktop: true, test_rust_server: true },
  );
  assert.deepEqual(
    classifyChanges(["legacy/electron/server/browser-access.ts"]).gates,
    { ...allFalse, typecheck: true, test_server: true, test_ui: true, test_scripts_desktop: true, test_windows: true, test_rust_server: true },
  );
});

test("ci-changes routes canonical design specs to GPUI validation", () => {
  assert.deepEqual(
    classifyChanges(["DESIGN.md"]).gates,
    { ...allFalse, test_gpui: true },
  );
  assert.deepEqual(
    classifyChanges([".impeccable/design.json"]).gates,
    { ...allFalse, test_gpui: true },
  );
});

test("ci-changes scopes Rust crate changes to their native Rust suites plus affected JS suites", () => {
  assert.deepEqual(
    classifyChanges(["server-rs/src/lib.rs"]).gates,
    { ...allFalse, test_rust_server: true, test_scripts_desktop: true, test_windows: true },
  );
  assert.deepEqual(
    classifyChanges(["desktop/gpui-prototype/compose-markup-fixtures.json"]).gates,
    { ...allFalse, test_gpui: true, test_scripts_desktop: true, test_windows: true, test_ui: true },
  );
  assert.deepEqual(
    classifyChanges(["public/brand/lockup-lumen.svg"]).gates,
    { ...allFalse, test_gpui: true, test_scripts_desktop: true },
  );
});

test("ci-changes scopes script changes to typecheck, scripts/desktop, and Windows tests", () => {
  assert.deepEqual(
    classifyChanges(["scripts/package-gpui-windows.mjs"]).gates,
    { ...allFalse, typecheck: true, test_scripts_desktop: true, test_windows: true },
  );
});

test("ci-changes runs everything for shared type changes", () => {
  assert.deepEqual(classifyChanges(["shared/types.ts"]).gates, allTrue);
});

test("ci-changes CLI prints key=value outputs suitable for GITHUB_OUTPUT", () => {
  const out = execFileSync(process.execPath, [scriptPath, "legacy/electron/src/themes.ts"], {
    encoding: "utf8",
  });
  assert.match(out, /^typecheck=true$/m);
  assert.match(out, /^test_ui=true$/m);
  assert.match(out, /^test_server=true$/m);
  assert.match(out, /^test_scripts_desktop=false$/m);
  assert.match(out, /^test_windows=false$/m);
  assert.match(out, /^reason=matched legacy\/electron\/src$/m);
});
