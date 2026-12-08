import path from "node:path";
import { drainService, pipeControl, waitForTrayStop } from "./service-control.mjs";

async function serve() {
  const profile = process.argv[2];
  if (!path.isAbsolute(profile ?? "") || !/^[a-f0-9]{64}$/.test(process.env.MAIL_DESKTOP_TOKEN ?? ""))
    throw new Error("Invalid profile service launch.");
  const control = pipeControl();
  const key = await control.key;
  if (typeof key !== "string" || !/^[A-Za-z0-9+/]{43}=$/.test(key))
    throw new Error("No valid profile key was supplied.");

  process.env.MAIL_DATA_KEY = key;
  process.env.MAIL_DATA_DIR = path.join(profile, "mail");
  process.env.MAIL_CONFIG_PATH = path.join(profile, "settings.env");
  process.env.MAIL_STATIC_DIR = path.join(profile, "no-preview-web-assets");
  process.env.EMC2_PREVIEW_READ_ONLY_CONFIG = "1";
  process.env.APP_URL = "http://127.0.0.1:32145";
  const { closeStore } = await import("../../legacy/electron/server/store.ts");
  delete process.env.MAIL_DATA_KEY;
  let server;
  try {
    const backend = await import("../../legacy/electron/server/index.ts");
    server = await backend.startServer(32145);
    control.ready(server);
    await waitForTrayStop(control.stop, backend);
    await drainService(backend);
  } finally {
    if (server) {
      server.closeAllConnections();
      await new Promise(resolve => server.close(resolve));
    }
    closeStore();
  }
}

try {
  await serve();
  process.exit(0);
} catch {
  process.exit(1);
}
