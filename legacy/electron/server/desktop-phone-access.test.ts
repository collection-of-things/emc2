import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { request, type Server } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import type { Draft } from "../shared/types.js";
import { quietImapWatch } from "./imap-watch-fixture.js";

const local = "http://127.0.0.1:32145";
const remote = "https://mail.synthetic-tailnet.ts.net:8444";
const desktopToken = "synthetic-desktop-token";
const cookieToken = "a".repeat(64);
const cookie = `__Host-emc2_desktop_browser_session=${cookieToken}`;
const phonePort = 32146;

function call(port: number, origin: string, route: string, extra: Record<string, string> = {}, method = "GET", body?: unknown) {
  return new Promise<{ status: number; text: string }>((resolve, reject) => {
    const req = request({
      hostname: "127.0.0.1", port, path: route, method, agent: false,
      headers: { Host: new URL(origin).host, Origin: origin, "Content-Type": "application/json", ...extra },
    }, res => {
      res.setEncoding("utf8");
      let text = "";
      res.on("data", chunk => { text += chunk; });
      res.on("end", () => resolve({ status: res.statusCode!, text }));
    });
    req.on("error", reject);
    req.end(body === undefined ? undefined : JSON.stringify(body));
  });
}

test("desktop phone ingress shares mail and draft writes but requires separate admission", async (t) => {
  const directory = await mkdtemp(path.join(tmpdir(), "emc2-desktop-phone-"));
  process.env.MAIL_DATA_DIR = directory;
  process.env.MAIL_CONFIG_PATH = path.join(directory, "absent.env");
  process.env.MAIL_DATA_KEY = Buffer.alloc(32, 42).toString("base64");
  process.env.MAIL_DESKTOP_TOKEN = desktopToken;
  process.env.MAIL_DESKTOP_PHONE_ACCESS = "1";
  process.env.APP_URL = local;
  const store = await import("./store.js");
  const { startServer } = await import("./index.js");
  const { desktopPhoneGate } = await import("./browser-preflight.js");
  assert.ok(desktopPhoneGate);
  let server: Server | undefined;
  const start = async () => {
    server = await startServer(0, undefined, undefined, undefined, quietImapWatch);
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    return address.port;
  };
  const stop = async () => {
    const running = server;
    server = undefined;
    if (running) await new Promise<void>((resolve, reject) => running.close(error => error ? reject(error) : resolve()));
  };
  t.after(async () => {
    await stop();
    store.closeStore();
    await rm(directory, { recursive: true, force: true });
  });

  store.put("account", "synthetic-account", { id: "synthetic-account", provider: "imap", email: "phone@example.test", credentials: {} });
  store.put("mail", "synthetic-mail", {
    id: "synthetic-mail", accountId: "synthetic-account", remoteId: "synthetic-remote",
    sender: "Synthetic sender", address: "sender@example.test", to: "phone@example.test",
    subject: "Synthetic inbox message", preview: "Synthetic message", body: "Synthetic message",
    date: 2, unread: true, category: "important", relevance: 2, reason: "",
    archived: false, snoozedUntil: null,
  });
  store.put("phoneCredential", "synthetic-phone", {
    id: "synthetic-phone", origin: remote, name: "Synthetic phone", createdAt: 1, userId: "synthetic-user",
    publicKey: "synthetic-public-key", counter: 0, browserTokens: [createHash("sha256").update(cookieToken).digest("hex")],
  });
  let port = await start();
  const desktop = { "X-Desktop-Token": desktopToken };
  const phone = { Cookie: cookie };
  const api = "/api/accounts/synthetic-account/drafts";
  assert.equal((await call(phonePort, remote, "/auth/session", phone)).status, 403, "trust alone does not enable the route");
  assert.equal((await call(phonePort, local, "/api/state", desktop)).status, 403, "the phone listener never accepts loopback admission");
  assert.equal((await call(port, local, "/api/state", phone)).status, 403, "a phone cookie never authenticates to the desktop listener");

  desktopPhoneGate.setTailnetOrigin(remote);
  assert.equal((await call(phonePort, remote, "/api/state", desktop)).status, 401);
  assert.equal((await call(phonePort, remote, "/api/state", { Cookie: `__Host-emc2_browser_session=${cookieToken}` })).status, 401);
  assert.equal((await call(phonePort, remote, "/auth/login", {}, "POST", {})).status, 403);
  assert.equal((await call(phonePort, remote, "/api/mcp", phone)).status, 403);
  assert.equal((await call(phonePort, remote, "/api/phone-devices", phone)).status, 403);
  const session = await call(phonePort, remote, "/api/csrf", phone);
  assert.equal(session.status, 200);
  const inbox = await call(phonePort, remote, "/api/state", { Cookie: `__Host-emc2_browser_session=${"b".repeat(64)}; ${cookie}` });
  assert.equal(inbox.status, 200);
  assert.deepEqual(JSON.parse(inbox.text).messages, JSON.parse((await call(port, local, "/api/state", desktop)).text).messages);
  for (const route of ["/api/bootstrap", "/api/state"]) {
    assert.equal(JSON.parse((await call(phonePort, remote, route, phone)).text).googleSignInOnDesktopOnly, true);
    assert.equal(JSON.parse((await call(port, local, route, desktop)).text).googleSignInOnDesktopOnly, undefined);
  }
  assert.equal(JSON.parse(inbox.text).messages[0].subject, "Synthetic inbox message");
  const { csrf } = JSON.parse(session.text);
  const desktopWrite = { ...desktop, "X-CSRF-Token": csrf };
  const phoneWrite = { ...phone, "X-CSRF-Token": csrf };
  assert.equal((await call(port, local, "/api/phone-devices/setup-link", desktopWrite, "POST", { confirm: true })).status, 400);
  assert.equal((await call(port, local, "/api/phone-devices/connect", { ...desktopWrite, Origin: "" }, "POST", { confirm: true })).status, 403);
  assert.equal((await call(port, local, "/api/phone-devices/connect", desktop, "POST", { confirm: true })).status, 403);
  const invitation = await call(port, local, "/api/phone-devices/connect", desktopWrite, "POST", { confirm: true });
  assert.equal(invitation.status, 200);
  assert.match(JSON.parse(invitation.text).pairing.qr, /^data:image\/png;base64,/);
  const content = { to: [], subject: "Synthetic draft", body: "Written on desktop" };
  const created = await call(port, local, api, desktopWrite, "POST", content);
  assert.equal(created.status, 201);
  const draft = JSON.parse(created.text) as Draft;
  const route = `${api}/${draft.id}`;
  assert.equal(JSON.parse((await call(phonePort, remote, route, phone)).text).body, content.body);
  assert.equal((await call(phonePort, remote, route, phoneWrite, "PUT", { ...content, body: "Edited on phone", revision: draft.revision })).status, 200);
  assert.equal(JSON.parse((await call(port, local, route, desktop)).text).body, "Edited on phone");
  assert.equal((await call(port, local, route, desktopWrite, "PUT", { ...content, revision: draft.revision })).status, 409);

  desktopPhoneGate.setTailnetOrigin(remote, Date.now() - 1);
  assert.equal((await call(phonePort, remote, route, phone)).status, 403);
  await stop();
  await assert.rejects(call(phonePort, remote, "/auth/session", phone), { code: "ECONNREFUSED" });
  port = await start();
  assert.equal((await call(phonePort, remote, route, phone)).status, 403);
  desktopPhoneGate.setTailnetOrigin(remote);
  assert.equal((await call(phonePort, remote, route, phone)).status, 200);
  assert.equal((await call(port, local, "/api/phone-devices/revoke", desktopWrite, "POST", { confirm: true, id: "synthetic-phone" })).status, 200);
  assert.equal((await call(phonePort, remote, route, phone)).status, 401);
});
