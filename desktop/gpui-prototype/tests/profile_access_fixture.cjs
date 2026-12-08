const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { createHash, randomBytes } = require("node:crypto");
const { once } = require("node:events");
const { readFileSync, statSync } = require("node:fs");
const { createServer } = require("node:net");
const path = require("node:path");

const preferences = {
  templates: [{ id: "synthetic", name: "Synthetic", subject: "Profile access", body: "Encrypted fixture" }],
  signatures: {},
};
const syntheticAccount = "preview-synthetic-account";
const syntheticDraft = { to: ["recipient@example.test"], subject: "Written in GPUI preview", body: "Disposable profile" };

async function store(mode, profile) {
  const key = readFileSync(0, "utf8");
  assert(/^[A-Za-z0-9+/]{43}=$/.test(key), "Invalid synthetic install key");
  process.env.MAIL_DATA_KEY = key;
  process.env.MAIL_DATA_DIR = path.join(profile, "mail");
  process.env.MAIL_CONFIG_PATH = path.join(profile, "settings.env");
  process.env.MAIL_DESKTOP_TOKEN = randomBytes(32).toString("hex");
  assertStore(profile);
  const { all, closeStore, put } = await import("../../../legacy/electron/server/store.ts");
  try {
    if (mode === "seed-account") {
      assert.equal(all("account").length, 0);
      put("account", syntheticAccount, { id: syntheticAccount, provider: "imap", email: "preview@example.test", credentials: {} });
      return;
    }
    if (mode === "verify-draft") {
      const [draft] = all("draft");
      assert.equal(draft.accountId, syntheticAccount);
      for (const [name, value] of Object.entries(syntheticDraft)) assert.deepEqual(draft[name], value);
      return;
    }
    assert.equal(all("account").length, 0);
    if (mode === "seed") {
      put("compose", "preferences", preferences);
      return;
    }
    const { startServer } = await import("../../../legacy/electron/server/index.ts");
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

function assertStore(profile) {
  assert(statSync(path.join(profile, "mail", "mail.sqlite"), { throwIfNoEntry: false })?.isFile(),
    "Electron did not create the database in the requested profile");
}

function useProfile(app) {
  const switchPrefix = "--user-data-dir=";
  const profile = process.argv.find(arg => arg.startsWith(switchPrefix))?.slice(switchPrefix.length);
  assert(path.isAbsolute(profile ?? ""));
  assert.equal(app.commandLine.getSwitchValue("user-data-dir"), profile);
  app.setPath("userData", profile);
  app.setPath("sessionData", profile);
  assert.equal(app.getPath("userData"), profile);
  return profile;
}

async function hold() {
  const { app, safeStorage } = require("electron");
  const profile = useProfile(app);
  app.setName("Emc²");
  assert(app.requestSingleInstanceLock(), "Electron fixture could not acquire its singleton lock");
  await app.whenReady();
  assertStore(profile);
  assert(safeStorage.isEncryptionAvailable());
  const key = safeStorage.decryptString(readFileSync(path.join(profile, "mail", "key.protected")));
  const mode = process.argv.includes("--verify-preview-draft") ? "verify-draft"
    : process.argv.includes("--seed-preview-account") ? "seed-account" : "seed";
  const result = spawnSync("node.exe", ["--import", "tsx", __filename, mode, profile], {
    input: key, encoding: "utf8", timeout: 15000, windowsHide: true,
  });
  assert.equal(result.status, 0, result.stderr);
  if (mode === "verify-draft") {
    process.stdout.write("PROFILE_DRAFT_VERIFIED\n");
    app.quit();
    return;
  }
  const releasePipe = process.env.EMC2_FIXTURE_RELEASE_PIPE;
  assert(releasePipe, "Missing Electron fixture release pipe");
  const releaseLine = "RELEASE_PROFILE\n";
  const release = createServer(socket => {
    let received = "";
    socket.setEncoding("utf8");
    socket.on("error", () => socket.destroy());
    socket.on("data", chunk => {
      received += chunk;
      if (received === releaseLine) {
        socket.destroy();
        release.close();
        app.quit();
      } else if (!releaseLine.startsWith(received)) {
        socket.destroy();
      }
    });
  });
  release.listen(releasePipe);
  await once(release, "listening");
  process.stdout.write(`PROFILE_LOCKED ${createHash("sha256").update(key).digest("hex")}\n`);
}

async function checkPreview(mode, executable) {
  const { startProfileService } = await import("../preview.mjs");
  const profile = path.join(process.env.APPDATA, "Emc²");
  if (mode === "launch-preview-busy") {
    await assert.rejects(async () => {
      const service = await startProfileService(executable, profile);
      await service.stop();
    }, /profile is already in use/);
    return;
  }
  const service = await startProfileService(executable, profile);
  try {
    const api = `http://127.0.0.1:${service.port}/api`;
    const headers = { "X-Desktop-Token": service.token, "Content-Type": "application/json" };
    assert.equal((await fetch(`${api}/state`, { signal: AbortSignal.timeout(5000) })).status, 403);
    const state = await fetch(`${api}/state`, { headers, signal: AbortSignal.timeout(5000) });
    assert.equal(state.status, 200);
    const { csrf, accounts } = await state.json();
    assert.equal(accounts.length, 1);
    assert.equal(accounts[0].id, syntheticAccount);
    const draft = `${api}/accounts/${syntheticAccount}/drafts`;
    const options = { method: "POST", body: JSON.stringify(syntheticDraft), signal: AbortSignal.timeout(5000) };
    assert.equal((await fetch(draft, { ...options, headers })).status, 403);
    const saved = await fetch(draft, { ...options, headers: { ...headers, "X-CSRF-Token": csrf } });
    assert.equal(saved.status, 201);
    process.stdout.write("PREVIEW_DRAFT_SAVED\n");
    for await (const _ of process.stdin) {}
  } finally {
    await service.stop();
  }
}

async function main() {
  if (process.versions.electron) {
    if (!process.argv.includes("--check-startup")) return hold();
    const { app } = require("electron");
    useProfile(app);
    app.setAppPath(path.resolve(__dirname, "../../.."));
    const requestLock = app.requestSingleInstanceLock.bind(app);
    app.requestSingleInstanceLock = (...args) => {
      const acquired = requestLock(...args);
      if (!acquired) process.stdout.write("PROFILE_LOCK_REFUSED\n");
      return acquired;
    };
    require(app.getAppPath());
    return;
  }
  const [, , mode, argument, profileArg] = process.argv;
  if (["seed", "read", "seed-account", "verify-draft"].includes(mode)) return store(mode, argument);
  if (mode === "launch-preview" || mode === "launch-preview-busy") return checkPreview(mode, argument);
  assert.equal(mode, "startup");
  assert(["refused", "opened"].includes(argument));
  assert(profileArg?.startsWith("--user-data-dir="));
  const profile = profileArg.slice("--user-data-dir=".length);
  assert(path.isAbsolute(profile));
  const result = spawnSync(require("electron"), [__filename, "--check-startup", profileArg], {
    encoding: "utf8", timeout: 60000, windowsHide: true,
  });
  assert.equal(result.status, 0, result.error?.message ?? result.stderr);
  const lines = result.stdout.split(/\r?\n/);
  const receipt = lines.find(line => line.startsWith('{"startup":"passed"'));
  assert.equal(lines.includes("PROFILE_LOCK_REFUSED"), argument === "refused", result.stdout);
  assert.equal(Boolean(receipt), argument === "opened", result.stdout);
  if (argument === "opened") {
    assert.equal(JSON.parse(receipt).database, "opened");
    assertStore(profile);
  }
}

main().catch(error => {
  console.error(error);
  if (process.versions.electron) require("electron").app.exit(1);
  else process.exit(1);
});
