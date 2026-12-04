import { fork, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";

const home = fileURLToPath(new URL(".", import.meta.url));
const systemEnv = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
  /^(path|systemroot|windir|comspec|systemdrive|temp|tmp|home|userprofile)$/i.test(name)));

function prepareIsolatedProfile() {
  const directory = mkdtempSync(path.join(tmpdir(), "emc2-gpui-preview-"));
  return {
    directory,
    key: randomBytes(32).toString("base64"),
    release: () => rmSync(directory, { recursive: true, force: true, maxRetries: 3 }),
  };
}

function processExit(child) {
  return new Promise(resolve => {
    child.once("exit", resolve);
    child.on("error", () => { if (!child.pid) resolve(null); });
  });
}

export async function startPreviewService(registeredCallback = false) {
  const loader = import.meta.resolve("tsx");
  const profile = prepareIsolatedProfile();
  const token = randomBytes(32).toString("hex");
  let child, closed, stopping;
  const stop = () => stopping ??= (async () => {
    if (child) {
      if (child.connected) child.disconnect();
      const deadline = setTimeout(() => child.kill("SIGKILL"), 7_000).unref();
      try { await closed; } finally { clearTimeout(deadline); }
    }
    profile.release();
  })();

  try {
    child = fork(fileURLToPath(new URL("preview-service.mjs", import.meta.url)), {
      cwd: profile.directory,
      env: { ...systemEnv, MAIL_DATA_KEY: profile.key, MAIL_DESKTOP_TOKEN: token,
        EMC2_PREVIEW_REGISTERED_CALLBACK: registeredCallback ? "1" : "0" },
      execArgv: ["--import", loader],
      stdio: ["ignore", "ignore", "ignore", "ipc"],
      windowsHide: true,
    });
    closed = processExit(child);
    const startup = new AbortController();
    const deadline = setTimeout(() => startup.abort(), 30_000).unref();
    let ready;
    try {
      ready = await Promise.race([
        once(child, "message", { signal: startup.signal }).then(([message]) => message),
        closed.then(() => undefined),
      ]);
    } finally { clearTimeout(deadline); startup.abort(); }
    if (ready?.address !== "127.0.0.1" || !Number.isInteger(ready.port) || ready.port < 1 || ready.port > 65535)
      throw new Error("The preview mail service did not provide a loopback port.");
    return { port: ready.port, token, directory: profile.directory, closed, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}

async function launch() {
  const args = process.argv.slice(2);
  const existing = args.length === 1 && args[0] === "--profile";
  if (process.platform !== "win32" || process.arch !== "x64" || (!existing && args.length))
    throw new Error("Usage on Windows x64: node desktop/gpui-prototype/preview.mjs [--profile]");
  const appData = process.env.APPDATA;
  if (existing && (!appData || !path.isAbsolute(appData)))
    throw new Error("The Windows roaming app data directory is unavailable.");
  const localData = process.env.LOCALAPPDATA;
  if (!localData || !path.isAbsolute(localData))
    throw new Error("The GPUI preview requires the Windows local app data directory.");
  const build = spawnSync("cargo", ["build", "--release", "--locked", "-j", "4"], {
    cwd: home, env: { ...process.env, CARGO_TARGET_DIR: path.join(home, "target") },
    stdio: "inherit", timeout: 900_000, windowsHide: true,
  });
  if (build.status !== 0) throw new Error("The GPUI preview build failed.");

  const interrupted = Promise.withResolvers();
  const interrupt = () => interrupted.resolve();
  process.once("SIGINT", interrupt);
  process.once("SIGTERM", interrupt);
  let service, client, closed;
  try {
    const executable = path.join(home, "target", "release", "emc2-gpui-prototype.exe");
    service = existing
      ? await startProfileService(executable, path.join(appData, "Emc²"))
      : await startPreviewService(true);
    client = spawn(executable, [], {
      cwd: home,
      env: {
        ...systemEnv,
        EMC2_PROTOTYPE_PORT: String(service.port),
        EMC2_PROTOTYPE_TITLE: existing ? "Emc² GPUI Preview (desktop profile)" : "Emc² GPUI Preview (synthetic profile)",
        EMC2_PREVIEW_IMAGE_PREF: path.join(localData, "Emc2 GPUI Preview", "remote-images"),
        MAIL_DESKTOP_TOKEN: service.token,
      },
      stdio: "ignore",
    });
    closed = processExit(client);
    await Promise.race([
      closed.then(code => { if (code !== 0) throw new Error("The GPUI preview window failed."); }),
      service.closed.then(() => { throw new Error("The preview mail service stopped unexpectedly."); }),
      interrupted.promise,
    ]);
  } finally {
    process.removeListener("SIGINT", interrupt);
    process.removeListener("SIGTERM", interrupt);
    if (client && client.exitCode === null && client.signalCode === null) client.kill();
    await Promise.all([closed, service?.stop()]);
  }
}

export async function startProfileService(executable, profile) {
  const token = randomBytes(32).toString("hex");
  const script = fileURLToPath(new URL("profile-service.mjs", import.meta.url));
  const child = spawn(executable, ["--profile-service", profile, process.execPath, script], {
    cwd: home,
    env: { ...systemEnv, MAIL_DESKTOP_TOKEN: token },
    stdio: ["pipe", "pipe", "ignore"],
    windowsHide: true,
  });
  child.stdin.on("error", () => {});
  const closed = processExit(child);
  const lines = createInterface({ input: child.stdout });
  let deadline;
  const stop = async () => {
    child.stdin.end();
    const timeout = setTimeout(() => child.kill(), 35_000).unref();
    try { await closed; } finally { clearTimeout(timeout); }
  };
  try {
    const ready = await Promise.race([
      (async () => {
        for await (const line of lines)
          if (line.startsWith("PROFILE_READY ")) return JSON.parse(line.slice("PROFILE_READY ".length));
        return undefined;
      })(),
      new Promise((_, reject) => {
        deadline = setTimeout(() => reject(new Error("The profile mail service did not start in time.")), 30_000).unref();
      }),
    ]);
    if (ready?.address !== "127.0.0.1" || ready.port !== 32145) {
      if (await closed === 2)
        throw new Error("The desktop profile is already in use. Close Electron or the other preview first.");
      throw new Error("Could not open the desktop profile. Confirm Electron is closed and the profile has its original protected key.");
    }
    return { port: ready.port, token, closed, stop };
  } catch (error) {
    await stop();
    throw error;
  } finally {
    clearTimeout(deadline);
    lines.close();
    child.stdout.resume();
  }
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try { await launch(); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
