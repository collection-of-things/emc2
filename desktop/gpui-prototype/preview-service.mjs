import assert from "node:assert/strict";
import { once } from "node:events";
import { randomUUID } from "node:crypto";
import path from "node:path";
import { drainService, pipeControl, waitForTrayStop } from "./service-control.mjs";

const control = process.send ? undefined : pipeControl();
if (control) process.env.MAIL_DATA_KEY = await control.key;
assert(/^[a-f0-9]{64}$/.test(process.env.MAIL_DESKTOP_TOKEN ?? ""));
assert(/^[A-Za-z0-9+/]{43}=$/.test(process.env.MAIL_DATA_KEY ?? ""));
const disconnected = control?.stop ?? once(process, "disconnect");
const directory = control ? process.argv[2] : process.cwd();
assert(path.isAbsolute(directory ?? ""));
process.env.MAIL_DATA_DIR = path.join(directory, "mail");
process.env.MAIL_CONFIG_PATH = path.join(directory, "settings.env");
process.env.MAIL_STATIC_DIR = path.join(directory, "no-web-assets");
process.env.APP_URL = "http://127.0.0.1:32145";
process.env.GOOGLE_CLIENT_ID = "synthetic-preview";
process.env.GOOGLE_CLIENT_SECRET = "synthetic-preview";

const { closeStore, get, put, transaction } = await import("../../legacy/electron/server/store.ts");
delete process.env.MAIL_DATA_KEY;
const backend = await import("../../legacy/electron/server/index.ts");
const { setOutboxOnlineCheck, startServer } = backend;
const { quietImapWatch, quietGmailRevision } = await import("../../legacy/electron/server/imap-watch-fixture.ts");
const { providers, parse, SentCopyError } = await import("../../legacy/electron/server/providers.ts");
const { google } = await import("../../legacy/electron/server/google-api.ts");
const { ImapFlow } = await import("imapflow");
const { default: nodemailer } = await import("nodemailer");

ImapFlow.prototype.connect = async () => {};
ImapFlow.prototype.mailboxOpen = async () => ({});
ImapFlow.prototype.close = () => {};
nodemailer.createTransport = () => ({ verify: async () => true });
google.auth.OAuth2.prototype.generateAuthUrl = function ({ state }) {
  const callback = new URL(this.redirectUri);
  callback.port = String(server.address().port);
  callback.search = new URLSearchParams({ state, code: "synthetic-preview" });
  return callback.href;
};
google.auth.OAuth2.prototype.getToken = async (code) => {
  if (code !== "synthetic-preview") throw new Error("Synthetic OAuth code required.");
  return { tokens: { refresh_token: "synthetic-preview" } };
};
google.gmail = () => ({ users: {
  getProfile: async () => ({ data: { emailAddress: "gmail-preview@example.test" } }),
  labels: { list: async () => ({ data: { labels: [] } }) },
} });

const accountId = randomUUID();
const id = `${accountId}:inbox/1`;
const fixtureDate = "Wed, 02 Dec 2026 12:00:00 +0000";
const body = "This is cached synthetic mail. The preview has not opened or connected a real account.";
const unavailable = async () => { throw new Error("Unavailable in the synthetic preview."); };
const excluded = new Set();
for (const provider of Object.keys(providers)) {
  providers[provider] = {
    async list(account) {
      const cached = get("mail", id);
      if (account.id === accountId) return cached && !excluded.has(cached.id) ? [cached] : [];
      await new Promise(resolve => setTimeout(resolve, 400));
      const incoming = await parse(account, "1", Buffer.from(
        `From: Example Sender <sender@example.test>\r\nTo: ${account.email}\r\nDate: ${fixtureDate}\r\nSubject: Synthetic sync\r\n\r\n${body}`
      ), true);
      const existing = get("mail", incoming.id);
      return excluded.has(incoming.id) ? [] : [existing ?? incoming];
    },
    sent: async () => ({ messages: [], truncated: false }),
    search: unavailable, thread: unavailable, images: unavailable, content: unavailable,
    async update(_account, mail, action) {
      if (action === "archive" || action === "trash") excluded.add(mail.id);
      if (action === "inbox") excluded.delete(mail.id);
    },
    updateFlags: async () => [],
    async send(_account, input) {
      if (input.to.includes("unknown@example.test")) throw new Error("Synthetic delivery interrupted.");
      if (input.to.includes("rejected@example.test"))
        throw Object.assign(new Error("Synthetic recipient rejected."), { responseCode: 550 });
      if (input.to.includes("sent-copy-warning@example.test"))
        throw new SentCopyError("Email was sent, but saving a Sent copy failed. Do not resend.");
    },
  };
}
transaction(() => {
  put("account", accountId, { id: accountId, email: "preview@example.test", provider: "imap", credentials: {} });
  put("mail", id, {
    id, accountId, remoteId: "1", sender: "Example Sender", address: "sender@example.test",
    to: "preview@example.test", subject: "Welcome to the GPUI preview", date: Date.parse(fixtureDate),
    preview: body, body, html: `<h2>Welcome to the GPUI preview</h2><p>${body}</p>`,
    unread: true, archived: false, category: "important", relevance: 3, snoozedUntil: null, reason: "",
  });
});
setOutboxOnlineCheck(() => true);
const server = await startServer(0, undefined, undefined, undefined, quietImapWatch, quietGmailRevision);
const [handle] = server.listeners("request");
server.removeListener("request", handle);
server.on("request", (request, response) => {
  let route;
  try {
    route = new URL(request.url, "http://127.0.0.1").pathname;
  } catch {
    response.writeHead(400, { "Content-Type": "application/json" });
    response.end('{"error":"Invalid request target."}');
    return;
  }
  const read = /^(?:state|csrf|compose-preferences|workspace|contacts|calendar\/events|logo\/[^/]+|messages\/search|oauth\/google(?:\/callback)?|messages\/[^/]+\/(?:body|remote-image|attachments\/[^/]+))$/;
  const write = /^(?:accounts\/imap|accounts\/[^/]+\/attachments|oauth\/google\/start|sync|inbox-autopilot|messages\/[^/]+\/(?:undo|forward|attachments\/[^/]+\/download)|outbox\/[^/]+\/(?:edit|reschedule|send))$/;
  const api = route.startsWith("/api/") && route.slice(5);
  const drafts = api && /^accounts\/[^/]+\/drafts(?:\/[^/]+)?$/.test(api);
  if (api && (request.method === "GET" && (read.test(api) || drafts || api === "outbox") ||
    request.method === "POST" && (write.test(api) || api === "send" || api === "messages/batch" || (drafts && api.endsWith("/drafts"))) ||
    request.method === "PATCH" && /^messages\/[^/]+$/.test(api) ||
    request.method === "PUT" && (api === "inbox-autopilot" || api === "compose-preferences" || (drafts && !api.endsWith("/drafts"))) ||
    request.method === "DELETE" && ((drafts && !api.endsWith("/drafts")) || /^outbox\/[^/]+$/.test(api)))) return handle(request, response);
  response.writeHead(403, { "Content-Type": "application/json" });
  response.end('{"error":"Unavailable in the synthetic preview."}');
});
if (control) {
  control.ready(server);
  await waitForTrayStop(disconnected, backend);
} else {
  if (process.connected) {
    const { address, port } = server.address();
    process.send({ address, port }, () => {});
  }
  await disconnected;
}
try {
  await drainService(backend);
} finally {
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
  closeStore();
}
