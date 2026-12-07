import assert from "node:assert/strict";
import { execFile, fork, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { createWriteStream, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir, release } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { setTimeout as delay } from "node:timers/promises";
import electron from "electron";

const home = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(home, "../..");
const results = path.join(home, "results");
const binary = path.join(home, "target", "release", "emc2-gpui-prototype.exe");
const idleSettleMs = 20_000;
const readerSettleMs = 5_000;
const runCommand = promisify(execFile);
const mode = process.argv[2] ?? "demo";
const automated = mode === "benchmark" || (mode === "smoke" && process.argv[3] === "--automated");
assert(process.platform === "win32" && process.arch === "x64");
assert(["demo", "smoke", "benchmark"].includes(mode));
const baseEnv = Object.fromEntries(Object.entries(process.env)
  .filter(([name]) => !/^(MAIL_|EMC2_|GOOGLE_|TYPESAFE_|JEV_|OPENAI_|ANTHROPIC_|ELECTRON_RUN_AS_NODE|APP_URL|NODE_OPTIONS)/i.test(name)));

// Build release GPUI and the production React assets used by the harness.
function build() {
  const native = spawnSync("cargo", ["build", "--release", "--locked", "-j", "4"], {
    cwd: home, env: { ...baseEnv, CARGO_TARGET_DIR: path.join(home, "target") },
    stdio: "inherit", windowsHide: true, timeout: 900_000,
  });
  if (native.status !== 0) throw native.error ?? new Error("GPUI build failed.");
  if (mode === "demo") return;
  const web = spawnSync(process.execPath, ["node_modules/vite/bin/vite.js", "build"], {
    cwd: repo, env: baseEnv, stdio: "inherit", windowsHide: true, timeout: 120_000,
  });
  if (web.status !== 0) throw web.error ?? new Error("React build failed.");
}

// Run one Windows measurement or native input action with a time limit.
async function windows(action, client, args = []) {
  const { stdout } = await runCommand("powershell.exe", [
    "-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
    "-File", path.join(home, "windows.ps1"),
    "-Action", action, "-Client", String(client.pid), ...args,
  ], { windowsHide: true, timeout: 30_000 });
  return stdout.trim();
}

// Attach immediately so early failures and readiness signals cannot get lost.
function monitor(child, file, show) {
  const log = createWriteStream(file);
  const lines = [];
  for (const input of [child.stdout, child.stderr]) {
    createInterface({ input }).on("line", (line) => {
      lines.push(line);
      log.write(line + "\n");
      if (show && /^(?:INBOX|READER)_/.test(line)) console.log(line);
    });
  }
  const exit = new Promise((resolve) => {
    child.once("error", (error) => resolve({ error }));
    child.once("exit", (code, signal) => resolve({ code, signal }));
  });
  child.once("close", () => log.end());
  return { lines, exit };
}

// Wait for a validated render marker or stop when the owned process fails.
async function rendered(child, lines, pattern) {
  for (let attempt = 0; attempt < 120; attempt++) {
    const error = lines.find((line) => /^(INBOX|READER)_ERROR /.test(line));
    if (error) throw new Error(error);
    const match = lines.map((line) => line.match(pattern)).find(Boolean);
    if (match) return match;
    if (child.exitCode !== null || child.signalCode) break;
    await delay(250);
  }
  throw new Error("Did not observe " + pattern + ". See the arm log.");
}

// Shut down only processes launched for this sample and wait for their exit.
async function stop(child, tracked, close) {
  if (!child?.pid) return;
  if (child.exitCode === null && !child.signalCode) {
    try { await close(); } catch {}
  }
  const deadline = new AbortController();
  const exited = await Promise.race([tracked.exit, delay(6000, undefined, { signal: deadline.signal })])
    .finally(() => deadline.abort());
  if (!exited) {
    await runCommand("taskkill.exe", ["/PID", String(child.pid), "/T", "/F"], {
      timeout: 5000, windowsHide: true,
    });
    await tracked.exit;
    throw new Error("Owned process required forced cleanup for PID " + child.pid);
  }
  if (exited.error) throw exited.error;
}

// Create one fresh service/profile and keep its full process tree in the measurement.
async function arm(kind, name, dimensions, takeSamples) {
  const directory = mkdtempSync(path.join(tmpdir(), "emc2-gpui-prototype-"));
  const env = {
    ...baseEnv,
    EMC2_PROTOTYPE_RUN: directory,
    MAIL_DATA_KEY: randomBytes(32).toString("base64"),
    MAIL_DESKTOP_TOKEN: randomBytes(32).toString("hex"),
    APP_URL: "http://127.0.0.1",
  };
  const service = fork(path.join(home, "service.mjs"), {
    cwd: repo, env, execArgv: ["--import", "tsx"], silent: true, windowsHide: true,
  });
  const serviceLog = monitor(service, path.join(results, name + "-service.log"));
  let client, clientLog;
  try {
    const { port, messages } = await Promise.race([
      new Promise((resolve) => service.once("message", resolve)),
      serviceLog.exit.then(() => { throw new Error("The synthetic service exited before startup."); }),
      delay(30_000, null, { ref: false }),
    ]) ?? {};
    assert(messages === 5000 && port > 0, "The synthetic service failed to start.");
    const { MAIL_DATA_KEY: _, ...clientEnv } = env;
    clientEnv.EMC2_PROTOTYPE_PORT = String(port);
    if (automated) clientEnv.EMC2_PROTOTYPE_AUTOMATED = "1";
    if (dimensions) {
      clientEnv.EMC2_PROTOTYPE_WIDTH = String(dimensions[0]);
      clientEnv.EMC2_PROTOTYPE_HEIGHT = String(dimensions[1]);
    }
    client = kind === "gpui"
      ? spawn(binary, [], { cwd: home, env: clientEnv, stdio: ["pipe", "pipe", "pipe"] })
      : spawn(electron, [path.join(home, "electron.cjs"), "--user-data-dir=" + path.join(directory, "electron")], {
        cwd: repo, env: clientEnv, stdio: ["pipe", "pipe", "pipe"],
      });
    clientLog = monitor(client, path.join(results, name + "-client.log"), true);
    const ready = await rendered(client, clientLog.lines, /^INBOX_READY 5000 5000 ([\d.]+) ([\d.]+)$/);
    const viewport = ready.slice(1).map(Number);
    if (dimensions) assert.deepEqual(viewport, dimensions, "Unmatched viewport dimensions.");
    if (mode === "demo") {
      const finish = await clientLog.exit;
      assert.equal(finish.code, 0, String(finish.error ?? finish.signal ?? "The prototype exited with an error."));
      return { viewport };
    }
    // Native keyboard smoke and controlled measurements both open the same message.
    const sample = async (settleMs) => {
      if (!takeSamples) return [];
      await delay(settleMs);
      return JSON.parse(await windows("sample", client, ["-Service", String(service.pid)]));
    };
    const idle = await sample(idleSettleMs);
    if (!automated) await windows("key", client, ["-Key", "Enter"]);
    else if (kind === "gpui") client.stdin.end("open\n");
    else writeFileSync(path.join(directory, "open-reader"), "");
    await rendered(client, clientLog.lines, /^READER_READY mail-0 true$/);
    const open = await sample(readerSettleMs);
    if (mode === "smoke" && !automated && kind === "gpui") {
      await windows("key", client, ["-Key", "Escape"]);
      await windows("key", client, ["-Key", "Down"]);
      await windows("key", client, ["-Key", "Enter"]);
      await rendered(client, clientLog.lines, /^READER_READY mail-1 true$/);
    }
    return { kind, viewport, idle, open };
  } finally {
    const stopped = await Promise.allSettled([
      stop(client, clientLog, () => windows("close", client)),
      stop(service, serviceLog, () => service.disconnect()),
    ]);
    // Only this launcher's fresh directory can be removed.
    assert.equal(path.dirname(directory), tmpdir());
    assert(path.basename(directory).startsWith("emc2-gpui-prototype-"));
    rmSync(directory, { recursive: true, force: true, maxRetries: 2 });
    const failure = stopped.find((result) => result.status === "rejected");
    if (failure) throw failure.reason;
  }
}

// Use each arm's median before taking the median across the three matched runs.
function summarize(arms) {
  const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
  const mib = (bytes) => Math.round(bytes / 1048576 * 10) / 10;
  return Object.fromEntries(["idle", "open"].map((phase) => [phase,
    Object.fromEntries(["electron", "gpui"].map((kind) => {
      const selected = arms.filter((arm) => arm.kind === kind);
      const client = selected.map((arm) => median(arm[phase].map((sample) => sample.client.privateResident)));
      const backend = selected.map((arm) => median(arm[phase].map((sample) => sample.service.privateResident)));
      const combined = selected.map((arm) => median(arm[phase].map((sample) =>
        sample.client.privateResident + sample.service.privateResident)));
      const commit = selected.map((arm) => median(arm[phase].map((sample) =>
        sample.client.privateCommit + sample.service.privateCommit)));
      return [kind, { clientMiB: mib(median(client)), serviceMiB: mib(median(backend)),
        combinedMiB: mib(median(combined)), combinedCommitMiB: mib(median(commit)) }];
    })),
  ]));
}

if (process.env.EMC2_PROTOTYPE_SKIP_BUILD !== "1") build();
assert(existsSync(binary), "Run once without EMC2_PROTOTYPE_SKIP_BUILD to build the prototype.");
mkdirSync(results, { recursive: true });
if (mode === "demo") {
  await arm("gpui", "demo");
} else {
  assert(existsSync(path.join(repo, "dist", "index.html")), "Build the Electron renderer first.");
  const trials = mode === "smoke" ? 1 : 3;
  const arms = [];
  let viewport;
  for (let pair = 0; pair < trials; pair++) {
    for (const kind of (pair % 2 === 0 ? ["gpui", "electron"] : ["electron", "gpui"])) {
      const name = mode + "-" + (pair + 1) + "-" + kind;
      console.log(name);
      const completed = await arm(kind, name, viewport, mode === "benchmark");
      viewport ??= completed.viewport;
      arms.push(completed);
    }
  }
  if (mode === "benchmark") {
    const summary = summarize(arms);
    const revision = spawnSync("git", ["rev-parse", "HEAD"], { cwd: repo, encoding: "utf8" }).stdout.trim();
    const electronVersion = JSON.parse(readFileSync(path.join(repo, "node_modules", "electron", "package.json"))).version;
    const receipt = { revision, electronVersion, gpuiVersion: "0.2.2", windows: release(),
      node: process.version, messages: 5000, viewport, idleSettleMs, readerSettleMs, arms, summary };
    writeFileSync(path.join(results, "windows-memory.json"), JSON.stringify(receipt, null, 2) + "\n");
    console.log(JSON.stringify(summary, null, 2));
  } else {
    console.log("Both Windows clients opened the formatted test message.");
    if (!automated) console.log("GPUI also opened the next row by keyboard.");
  }
}
