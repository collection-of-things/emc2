import { fork, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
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
  if (process.platform !== "win32" || process.arch !== "x64" || process.argv.length !== 2)
    throw new Error("The GPUI preview requires Windows x64 and does not accept profile arguments.");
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
    service = await startPreviewService(true);
    client = spawn(path.join(home, "target", "release", "emc2-gpui-prototype.exe"), [], {
      cwd: home,
      env: {
        ...systemEnv,
        EMC2_PROTOTYPE_PORT: String(service.port),
        EMC2_PROTOTYPE_TITLE: "Emc² GPUI Preview (synthetic profile)",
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

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try { await launch(); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
