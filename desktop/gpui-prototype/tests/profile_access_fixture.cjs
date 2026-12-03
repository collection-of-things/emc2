const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { createHash, randomBytes } = require("node:crypto");
const { existsSync, readFileSync } = require("node:fs");
const path = require("node:path");

const preferences = {
  templates: [{ id: "synthetic", name: "Synthetic", subject: "Profile access", body: "Encrypted fixture" }],
  signatures: {},
};

async function store(mode, profile) {
  const key = readFileSync(0, "utf8");
  assert(/^[A-Za-z0-9+/]{43}=$/.test(key), "Invalid synthetic install key");
  process.env.MAIL_DATA_KEY = key;
  process.env.MAIL_DATA_DIR = path.join(profile, "mail");
  process.env.MAIL_CONFIG_PATH = path.join(profile, "settings.env");
  process.env.MAIL_DESKTOP_TOKEN = randomBytes(32).toString("hex");
  const { all, closeStore, put } = await import("../../../server/store.ts");
  try {
    assert.equal(all("account").length, 0);
    if (mode === "seed") {
      put("compose", "preferences", preferences);
      return;
    }
    const { startServer } = await import("../../../server/index.ts");
    const http = await startServer(0);
    try {
      const response = await fetch(`http://127.0.0.1:${http.address().port}/api/compose-preferences`, {
        headers: { "X-Desktop-Token": process.env.MAIL_DESKTOP_TOKEN },
        signal: AbortSignal.timeout(5000),
      });
      assert.equal(response.status, 200);
      assert.deepEqual(await response.json(), preferences);
    } finally {
      await new Promise((resolve) => {
        http.close(resolve);
        http.closeAllConnections();
      });
    }
  } finally {
    closeStore();
  }
}

async function hold() {
  const { app, safeStorage } = require("electron");
  const profile = app.commandLine.getSwitchValue("user-data-dir");
  assert(path.isAbsolute(profile));
  assert(existsSync(path.join(profile, "mail", "mail.sqlite")));
  app.setPath("userData", profile);
  assert(app.requestSingleInstanceLock());
  await app.whenReady();
  assert(safeStorage.isEncryptionAvailable());
  const key = safeStorage.decryptString(readFileSync(path.join(profile, "mail", "key.protected")));
  const result = spawnSync("node.exe", ["--import", "tsx", __filename, "seed", profile], {
    input: key, encoding: "utf8", timeout: 15000, windowsHide: true,
  });
  assert.equal(result.status, 0, result.stderr);
  process.stdout.write(`PROFILE_LOCKED ${createHash("sha256").update(key).digest("hex")}\n`);
  process.stdin.resume();
  process.stdin.on("end", () => app.quit());
  setTimeout(() => app.exit(2), 15000).unref();
}

async function main() {
  if (process.versions.electron) return hold();
  const [, , mode, argument, profileArg] = process.argv;
  if (mode === "seed" || mode === "read") return store(mode, argument);
  assert.equal(mode, "startup");
  assert(["refused", "opened"].includes(argument));
  assert(profileArg?.startsWith("--user-data-dir="));
  const result = spawnSync(require("electron"), [".", "--check-startup", profileArg], {
    encoding: "utf8", timeout: 60000, windowsHide: true,
  });
  assert.equal(result.status, 0, result.error?.message ?? result.stderr);
  const opened = result.stdout.split(/\r?\n/).some(line => line.includes('"startup":"passed"'));
  assert.equal(opened, argument === "opened", result.stdout);
}

main().catch(error => {
  console.error(error);
  if (process.versions.electron) require("electron").app.exit(1);
  else process.exit(1);
});
