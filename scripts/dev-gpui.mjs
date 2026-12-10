import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(import.meta.dirname, "..");

/** Parse CLI flags for the GPUI + Rust mail service dev launcher. */
export function parseDevArgs(argv) {
  let release = false;
  let checkStartup = false;
  let noBuild = false;
  let profile = null;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--release") release = true;
    else if (arg === "--check-startup") checkStartup = true;
    else if (arg === "--no-build") noBuild = true;
    else if (arg === "--profile") {
      const value = argv[++i];
      if (!value) throw new Error("Expected a directory path after --profile.");
      profile = path.resolve(value);
    } else if (arg === "--help" || arg === "-h") {
      return { help: true, release, checkStartup, noBuild, profile };
    } else {
      throw new Error(`Unknown option: ${arg}`);
    }
  }
  return { help: false, release, checkStartup, noBuild, profile };
}

/** Resolve the Cargo build profile directory and binary paths for both Rust crates. */
export function resolveRustBinaries(repoRoot, { release = false, platform = process.platform } = {}) {
  const mode = release ? "release" : "debug";
  const ext = platform === "win32" ? ".exe" : "";
  return {
    service: path.join(repoRoot, "server-rs", "target", mode, `emc2-mail-service${ext}`),
    frontend: path.join(repoRoot, "desktop", "gpui-prototype", "target", mode, `emc2-gpui-prototype${ext}`),
  };
}

/** Resolve safe Cargo parallelism so Windows dev machines do not exhaust the paging file. */
export function resolveCargoJobs(env = process.env) {
  const parsed = Number.parseInt(env.EMC2_CARGO_JOBS ?? "1", 10);
  return Number.isInteger(parsed) && parsed > 0 ? String(parsed) : "1";
}

function reserveLoopbackPort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      const port = typeof address === "object" && address ? address.port : 0;
      server.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

function buildCrate(manifestPath, targetDir, { release, jobs, bin }) {
  const args = [
    "build",
    "--locked",
    "--manifest-path", manifestPath,
    "--target-dir", targetDir,
    "-j", jobs,
  ];
  if (release) args.push("--release");
  if (bin) args.push("--bin", bin);
  const result = spawnSync("cargo", args, {
    cwd: root,
    stdio: "inherit",
    windowsHide: true,
  });
  if (result.status !== 0) {
    throw new Error(`Cargo build failed for ${manifestPath}`);
  }
}

async function waitForService(port, token, child, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null || child.signalCode !== null) {
      throw new Error(`Rust mail service exited early (${child.signalCode ?? `code ${child.exitCode}`}).`);
    }
    try {
      const res = await fetch(`http://127.0.0.1:${port}/api/state`, {
        headers: { "X-Desktop-Token": token },
        signal: AbortSignal.timeout(1_500),
      });
      if (res.ok) {
        const body = await res.json().catch(() => null);
        if (body && typeof body.mailCursor === "string" && Array.isArray(body.messages)) {
          const unauth = await fetch(`http://127.0.0.1:${port}/api/state`, {
            signal: AbortSignal.timeout(1_500),
          });
          if (unauth.status === 401 || unauth.status === 403) return;
        }
      }
    } catch {
      // Service still binding its loopback listener.
    }
    await new Promise((resolve) => setTimeout(resolve, 120));
  }
  throw new Error("Timed out waiting for the Rust mail service to become ready.");
}

async function stopService(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise((resolve) => child.once("exit", resolve));
  try {
    child.stdin?.end();
  } catch {
    // Ignore already closed stdin.
  }
  const timer = setTimeout(() => {
    if (child.exitCode === null && child.signalCode === null) child.kill();
  }, 35_000);
  timer.unref();
  try {
    await exited;
  } finally {
    clearTimeout(timer);
  }
}

async function run() {
  const options = parseDevArgs(process.argv.slice(2));
  if (options.help) {
    console.log("Usage: node scripts/dev-gpui.mjs [--release] [--no-build] [--check-startup] [--profile <dir>]");
    return;
  }

  const jobs = resolveCargoJobs(process.env);
  if (!options.noBuild) {
    buildCrate(
      path.join(root, "server-rs", "Cargo.toml"),
      path.join(root, "server-rs", "target"),
      { release: options.release, jobs },
    );
    if (!options.checkStartup) {
      buildCrate(
        path.join(root, "desktop", "gpui-prototype", "Cargo.toml"),
        path.join(root, "desktop", "gpui-prototype", "target"),
        { release: options.release, jobs, bin: "emc2-gpui-prototype" },
      );
    }
  }

  const binaries = resolveRustBinaries(root, { release: options.release });
  if (!existsSync(binaries.service)) {
    throw new Error(`Missing Rust mail service binary: ${binaries.service}`);
  }
  if (!options.checkStartup && !existsSync(binaries.frontend)) {
    throw new Error(`Missing GPUI binary: ${binaries.frontend}`);
  }

  const temporaryProfile = !options.profile;
  const profileDir = options.profile ?? mkdtempSync(path.join(tmpdir(), "emc2-gpui-dev-"));
  let service = null;

  try {
    const mailDir = path.join(profileDir, "mail");
    if (!temporaryProfile && existsSync(mailDir) && readdirSync(mailDir).length > 0) {
      throw new Error("Existing --profile directory already contains mail data; dev-gpui uses an ephemeral key and requires a fresh profile directory.");
    }
    mkdirSync(mailDir, { recursive: true });

    const port = await reserveLoopbackPort();
    const token = randomBytes(32).toString("hex");
    const key = randomBytes(32).toString("base64");

    service = spawn(binaries.service, [], {
      cwd: profileDir,
      env: {
        ...process.env,
        SERVER_PORT: String(port),
        MAIL_DATA_DIR: mailDir,
        MAIL_CONFIG_PATH: path.join(profileDir, "settings.env"),
        MAIL_DATA_KEY: key,
        MAIL_DESKTOP_TOKEN: token,
        MAIL_DESKTOP_SIDECAR: "1",
        MAIL_DESKTOP_DRAIN_ON_EXIT: "1",
      },
      stdio: ["pipe", "inherit", "inherit"],
      detached: process.platform !== "win32",
      windowsHide: true,
    });
    service.stdin.on("error", () => {});
    const serviceSpawnError = new Promise((_, reject) => {
      service.once("error", reject);
    });

    service.stdin.write("1");
    await Promise.race([waitForService(port, token, service), serviceSpawnError]);

    if (options.checkStartup) {
      console.log(`PASS: GPUI dev Rust mail service ready on 127.0.0.1:${port}`);
      return;
    }

    const frontendEnv = {
      ...process.env,
      EMC2_PROTOTYPE_PORT: String(port),
      MAIL_DESKTOP_TOKEN: token,
      EMC2_PREVIEW_IMAGE_PREF: path.join(profileDir, "remote-images"),
      EMC2_PROTOTYPE_TITLE: "Emc² (Dev)",
    };
    const frontend = spawn(binaries.frontend, [], {
      cwd: root,
      env: frontendEnv,
      stdio: "inherit",
    });

    const forwardSignal = () => {
      if (frontend.exitCode === null) frontend.kill();
    };
    process.once("SIGINT", forwardSignal);
    process.once("SIGTERM", forwardSignal);

    process.exitCode = await new Promise((resolve, reject) => {
      frontend.once("error", reject);
      frontend.once("exit", (code) => resolve(code ?? 1));
    });
  } finally {
    await stopService(service);
    if (temporaryProfile) {
      rmSync(profileDir, { recursive: true, force: true, maxRetries: 3 });
    }
  }
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try {
    await run();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
