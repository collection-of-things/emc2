import { fork, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";

const home = fileURLToPath(new URL(".", import.meta.url));
function systemEnvironment(env) {
  return Object.fromEntries(Object.entries(env).filter(([name]) =>
    /^(path|systemroot|windir|comspec|systemdrive|temp|tmp|home|userprofile)$/i.test(name)));
}
const systemEnv = systemEnvironment(process.env);

export function previewTrayEnvironment(env, existing = false) {
  const appearance = env.EMC2_GPUI_APPEARANCE;
  return {
    ...systemEnvironment(env),
    ...(existing ? profileTrustEnvironment(env) : {}),
    ...(appearance === "light" || appearance === "dark"
      ? { EMC2_GPUI_APPEARANCE: appearance } : {}),
  };
}

export function profileTrustEnvironment(env) {
  const trust = {};
  for (const [name, value] of Object.entries(env)) {
    const key = name.toUpperCase();
    if (!value) continue;
    if (["NODE_EXTRA_CA_CERTS", "SSL_CERT_FILE", "SSL_CERT_DIR"].includes(key))
      trust[key] = path.resolve(value);
    else if (key === "NODE_USE_SYSTEM_CA")
      trust[key] = value;
  }
  return trust;
}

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

export async function startPreviewService() {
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
      env: { ...systemEnv, MAIL_DATA_KEY: profile.key, MAIL_DESKTOP_TOKEN: token },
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

  const release = path.join(home, "target", "release");
  const tray = spawn(path.join(release, "emc2-preview-tray.exe"), [
    process.execPath, home, path.join(release, "emc2-gpui-prototype.exe"),
    path.join(localData, "Emc2 GPUI Preview", "remote-images"),
    ...(existing ? [path.join(appData, "Emc²")] : []),
  ], { env: previewTrayEnvironment(process.env, existing),
    detached: true, stdio: "ignore", windowsHide: true });
  await once(tray, "spawn");
  tray.unref();
}

export async function startProfileService(executable, profile) {
  const token = randomBytes(32).toString("hex");
  const script = fileURLToPath(new URL("profile-service.mjs", import.meta.url));
  const child = spawn(executable, ["--profile-service", profile, process.execPath, script], {
    cwd: home,
    env: { ...systemEnv, ...profileTrustEnvironment(process.env), MAIL_DESKTOP_TOKEN: token },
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
