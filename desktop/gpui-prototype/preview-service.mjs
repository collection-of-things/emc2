import assert from "node:assert/strict";
import { once } from "node:events";
import { randomUUID } from "node:crypto";
import path from "node:path";

assert(process.connected && process.send);
assert(/^[a-f0-9]{64}$/.test(process.env.MAIL_DESKTOP_TOKEN ?? ""));
assert(/^[A-Za-z0-9+/]{43}=$/.test(process.env.MAIL_DATA_KEY ?? ""));
const disconnected = once(process, "disconnect");
const directory = process.cwd();
process.env.MAIL_DATA_DIR = path.join(directory, "mail");
process.env.MAIL_CONFIG_PATH = path.join(directory, "settings.env");
process.env.MAIL_STATIC_DIR = path.join(directory, "no-web-assets");
process.env.APP_URL = "http://127.0.0.1";

const { closeStore, put, transaction } = await import("../../server/store.ts");
delete process.env.MAIL_DATA_KEY;
const { quiesceMail, setOutboxOnlineCheck, startServer } = await import("../../server/index.ts");
const { quietImapWatch, quietGmailRevision } = await import("../../server/imap-watch-fixture.ts");

const accountId = randomUUID();
const id = `${accountId}:inbox/1`;
const body = "This is cached synthetic mail. The preview has not opened or connected a real account.";
transaction(() => {
  put("account", accountId, { id: accountId, email: "preview@example.test", provider: "imap", credentials: {} });
  put("mail", id, {
    id, accountId, remoteId: "1", sender: "Example Sender", address: "sender@example.test",
    to: "preview@example.test", subject: "Welcome to the GPUI preview", date: Date.now(),
    preview: body, body, html: `<h2>Welcome to the GPUI preview</h2><p>${body}</p>`,
    unread: true, archived: false, category: "important", relevance: 3, snoozedUntil: null, reason: "",
  });
});
setOutboxOnlineCheck(() => false);
const server = await startServer(0, undefined, undefined, undefined, quietImapWatch, quietGmailRevision);
if (process.connected) {
  const { address, port } = server.address();
  process.send({ address, port }, () => {});
}
await disconnected;
try {
  await quiesceMail(5_000);
} finally {
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
  closeStore();
}
