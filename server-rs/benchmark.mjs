import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

assert.equal(process.platform, "linux", "memory metrics use Linux smaps_rollup");
const release = fileURLToPath(new URL("target/release/emc2-mail-service", import.meta.url));
const root = fileURLToPath(new URL("../", import.meta.url));
const fixture = fileURLToPath(new URL("tests/node-fixture.mjs", import.meta.url));
const directory = mkdtempSync(path.join(tmpdir(), "emc2-rust-benchmark-"));
const profile = path.join(directory, "mail");
const bundle = path.join(directory, "node-service.cjs");
const token = randomBytes(32).toString("hex");
const mailboxSize = process.argv.includes("--state") ? 34000 : 0;
const env = {
  PATH: process.env.PATH,
  HOME: directory,
  NODE_PATH: path.join(root, "node_modules"),
  MAIL_DATA_DIR: profile,
  MAIL_DATA_KEY: randomBytes(32).toString("base64"),
  MAIL_DESKTOP_TOKEN: token,
  SERVER_PORT: "0",
};

function request(port, endpoint, collect = false) {
  return new Promise((resolve, reject) => {
    const request = http.get({
      host: "127.0.0.1", port, path: endpoint, agent: false, headers: { "X-Desktop-Token": token },
    }, response => {
      const chunks = [];
      if (collect) response.on("data", chunk => chunks.push(chunk));
      else response.resume();
      response.on("end", () => response.statusCode === 200 ? resolve(chunks) : reject(new Error(`${endpoint} returned ${response.statusCode}`)));
      response.on("error", reject);
    });
    request.on("error", reject);
  });
}

function memory(pid) {
  const text = readFileSync(`/proc/${pid}/smaps_rollup`, "utf8");
  const kib = key => Number(new RegExp(`^${key}: +([0-9]+)`, "m").exec(text)[1]);
  return { rssMiB: kib("Rss") / 1024, privateMiB: (kib("Private_Clean") + kib("Private_Dirty")) / 1024 };
}

async function sample(program, args, rust = false) {
  const start = performance.now();
  const child = spawn(program, args, { cwd: root, env, stdio: ["ignore", rust ? "inherit" : "pipe", rust ? "pipe" : "inherit"] });
  const exited = once(child, "exit");
  const readiness = rust ? child.stderr : child.stdout;
  const output = createInterface({ input: readiness });
  try {
    const port = await Promise.race([
      (async () => {
        for await (const line of output) {
          const match = /Server running at .*127\.0\.0\.1:(\d+)/.exec(line);
          if (match) return Number(match[1]);
          if (rust) console.error(line);
        }
        throw new Error("Service did not announce a loopback port");
      })(),
      exited.then(([code]) => { throw new Error(`Service exited before readiness: ${code}`); }),
    ]);
    await request(port, "/api/bootstrap");
    const bootstrapMs = performance.now() - start;
    await delay(500);
    const result = { bootstrapMs, ...memory(child.pid) };
    if (mailboxSize) {
      const stateStart = performance.now();
      const chunks = await request(port, "/api/state", true);
      result.coldStateMs = performance.now() - stateStart;
      const state = JSON.parse(Buffer.concat(chunks));
      assert.equal(state.mailMode, "snapshot");
      assert.equal(state.messages.length, mailboxSize);
    }
    return result;
  } finally {
    output.close();
    readiness.resume();
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
    const timeout = setTimeout(() => child.kill("SIGKILL"), 3000);
    try { await exited; } finally { clearTimeout(timeout); }
  }
}

try {
  const seedArgs = mailboxSize ? ["state", String(mailboxSize)] : [];
  const seed = spawnSync(process.execPath, ["--import", "tsx", fixture, "seed", profile, ...seedArgs], { cwd: root, env, stdio: "inherit" });
  assert.equal(seed.status, 0);
  await build({ entryPoints: [fixture], outfile: bundle, bundle: true, platform: "node", format: "cjs", target: "node24", packages: "external" });
  const results = { node: [], rust: [] };
  for (let round = 0; round < 7; round++) {
    for (const mode of round % 2 ? ["rust", "node"] : ["node", "rust"]) {
      results[mode].push(mode === "node" ? await sample(process.execPath, [bundle, "serve", profile]) : await sample(release, [], true));
    }
  }
  const summary = Object.fromEntries(Object.entries(results).map(([mode, samples]) => [mode,
    Object.fromEntries(Object.keys(samples[0]).map(key => {
      const sorted = samples.map(sample => sample[key]).sort((a, b) => a - b);
      return [key, { median: sorted[3], min: sorted[0], max: sorted.at(-1) }];
    })),
  ]));
  console.log(JSON.stringify({ runsPerArm: 7, mailboxSize, summary, results }));
} finally {
  rmSync(directory, { recursive: true, force: true });
}
