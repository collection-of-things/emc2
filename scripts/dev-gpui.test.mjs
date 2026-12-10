import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { parseDevArgs, resolveCargoJobs, resolveRustBinaries } from "./dev-gpui.mjs";

test("parseDevArgs handles defaults, flags, and rejects unknown options", () => {
  assert.deepEqual(parseDevArgs([]), {
    help: false,
    release: false,
    checkStartup: false,
    noBuild: false,
    profile: null,
  });
  assert.deepEqual(parseDevArgs(["--release", "--no-build", "--check-startup", "--profile", "tmp-profile"]), {
    help: false,
    release: true,
    checkStartup: true,
    noBuild: true,
    profile: path.resolve("tmp-profile"),
  });
  assert.equal(parseDevArgs(["--help"]).help, true);
  assert.throws(() => parseDevArgs(["--profile"]), /Expected a directory path/);
  assert.throws(() => parseDevArgs(["--bogus"]), /Unknown option/);
});

test("resolveRustBinaries selects platform extensions and debug/release folders", () => {
  const win = resolveRustBinaries("/repo", { release: false, platform: "win32" });
  assert.equal(win.service, path.join("/repo", "server-rs", "target", "debug", "emc2-mail-service.exe"));
  assert.equal(win.frontend, path.join("/repo", "desktop", "gpui-prototype", "target", "debug", "emc2-gpui-prototype.exe"));

  const linux = resolveRustBinaries("/repo", { release: true, platform: "linux" });
  assert.equal(linux.service, path.join("/repo", "server-rs", "target", "release", "emc2-mail-service"));
  assert.equal(linux.frontend, path.join("/repo", "desktop", "gpui-prototype", "target", "release", "emc2-gpui-prototype"));
});

test("resolveCargoJobs defaults to 1 and accepts positive overrides", () => {
  assert.equal(resolveCargoJobs({}), "1");
  assert.equal(resolveCargoJobs({ EMC2_CARGO_JOBS: "4" }), "4");
  assert.equal(resolveCargoJobs({ EMC2_CARGO_JOBS: "0" }), "1");
  assert.equal(resolveCargoJobs({ EMC2_CARGO_JOBS: "abc" }), "1");
});
