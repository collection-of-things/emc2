import { once } from "node:events";
import path from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

async function serve() {
  const profile = process.argv[2];
  if (!path.isAbsolute(profile ?? "") || !/^[a-f0-9]{64}$/.test(process.env.MAIL_DESKTOP_TOKEN ?? ""))
    throw new Error("Invalid profile service launch.");
  const input = createInterface({ input: process.stdin });
  const stop = once(input, "close");
  const key = await Promise.race([once(input, "line").then(([line]) => line), stop]);
  if (typeof key !== "string" || !/^[A-Za-z0-9+/]{43}=$/.test(key))
    throw new Error("No valid profile key was supplied.");

  process.env.MAIL_DATA_KEY = key;
  process.env.MAIL_DATA_DIR = path.join(profile, "mail");
  process.env.MAIL_CONFIG_PATH = path.join(profile, "settings.env");
  process.env.MAIL_STATIC_DIR = path.join(profile, "no-preview-web-assets");
  process.env.EMC2_PREVIEW_READ_ONLY_CONFIG = "1";
  process.env.APP_URL = "http://127.0.0.1:32145";
  const { closeStore } = await import("../../server/store.ts");
  delete process.env.MAIL_DATA_KEY;
  let server;
  try {
    const { holdPendingOutbox, quiesceMail, startServer } = await import("../../server/index.ts");
    server = await startServer(32145);
    const { address, port } = server.address();
    process.stdout.write(`PROFILE_READY ${JSON.stringify({ address, port })}\n`);
    await stop;
    holdPendingOutbox();
    // Do not release the store lock while an admitted send or storage maintenance is still running.
    for (;;) {
      try {
        await quiesceMail(30_000);
        break;
      } catch {
        await delay(1_000);
      }
    }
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
