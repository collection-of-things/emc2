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
});

test("ci-changes skips all suites for docs and changelog-only changes", () => {
  assert.deepEqual(
    classifyChanges(["README.md", "docs/development.md", "changes/foo.changed.md"]).gates,
    allFalse,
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

test("ci-changes scopes Rust crate changes to their native Rust suites plus affected script suites", () => {
  assert.deepEqual(
    classifyChanges(["server-rs/src/lib.rs"]).gates,
    { ...allFalse, test_rust_server: true, test_scripts: true, test_windows: true },
  );
  assert.deepEqual(
    classifyChanges(["desktop/gpui-prototype/compose-markup-fixtures.json"]).gates,
    { ...allFalse, test_gpui: true, test_scripts: true, test_windows: true },
  );
  assert.deepEqual(
    classifyChanges(["public/brand/lockup-lumen.svg"]).gates,
    { ...allFalse, test_gpui: true, test_scripts: true },
  );
});

test("ci-changes scopes script changes to scripts and Windows tests", () => {
  assert.deepEqual(
    classifyChanges(["scripts/package-gpui-windows.mjs"]).gates,
    { ...allFalse, test_scripts: true, test_windows: true },
  );
});

test("ci-changes runs everything for shared policy changes", () => {
  assert.deepEqual(classifyChanges(["shared/mail-content-policy.json"]).gates, allTrue);
});

test("ci-changes CLI prints key=value outputs suitable for GITHUB_OUTPUT", () => {
  const out = execFileSync(process.execPath, [scriptPath, "server-rs/src/main.rs"], {
    encoding: "utf8",
  });
  assert.match(out, /^test_rust_server=true$/m);
  assert.match(out, /^test_scripts=true$/m);
  assert.match(out, /^test_windows=true$/m);
  assert.match(out, /^test_gpui=false$/m);
  assert.match(out, /^reason=matched server-rs$/m);
});
