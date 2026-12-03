import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { request as httpRequest } from "node:http";
import path from "node:path";
import { test } from "node:test";
import { startPreviewService } from "../desktop/gpui-prototype/preview.mjs";

test("the preview uses an isolated encrypted profile and the desktop HTTP session", { timeout: 45_000 }, async () => {
  const service = await startPreviewService();
  const origin = `http://127.0.0.1:${service.port}`;
  const request = (route, options) => fetch(`${origin}/api/${route}`, {
    ...options,
    headers: { "X-Desktop-Token": service.token, ...options?.headers },
    signal: AbortSignal.timeout(5_000),
  });
  try {
    const database = path.join(service.directory, "mail");
    assert.ok(existsSync(path.join(database, "mail.sqlite")));
    assert.equal(existsSync(path.join(database, "key")), false);
    assert.equal((await fetch(`${origin}/api/state`, { signal: AbortSignal.timeout(5_000) })).status, 403);
    assert.equal((await request("state", { headers: { Origin: "https://example.test" } })).status, 403);
    const invalidTarget = await new Promise((resolve, reject) => {
      httpRequest(origin, { path: "//[", signal: AbortSignal.timeout(5_000) }, response => {
        response.resume();
        resolve(response.statusCode);
      }).on("error", reject).end();
    });
    assert.equal(invalidTarget, 400);

    const { messages } = await (await request("state")).json();
    assert.equal(messages.length, 1);
    const { id, accountId, contentVersion, inboxTab } = messages[0];
    assert.equal(inboxTab, "primary");
    assert.match(id, /:inbox\/1$/);
    const body = `messages/${encodeURIComponent(id)}/body?${new URLSearchParams({ accountId, contentVersion })}`;
    assert.equal((await (await request(body)).json()).mail.id, id);
    const native = await (await request(body + "&view=native")).json();
    assert.equal(native.nodes[0].tag, "h2");
    assert.equal(native.nodes[0].children[0].text, "Welcome to the GPUI preview");
    assert.equal(native.html, undefined);
    const hidden = await (await request(body + "&view=native&privacy=1")).json();
    assert.notEqual(hidden.sender, native.sender);
    assert.notEqual(hidden.address, native.address);
    assert.equal((await request(body.replace(contentVersion, "stale") + "&view=native")).status, 409);

    const write = {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled: false, tabs: [] }),
    };
    assert.equal((await request("inbox-autopilot", write)).status, 403);
    const { csrf } = await (await request("csrf")).json();
    assert.ok(csrf);
    write.headers["X-CSRF-Token"] = csrf;
    assert.equal((await request("inbox-autopilot", write)).status, 200);

    const post = (route, body = {}) => request(route, {
      method: "POST", headers: write.headers, body: JSON.stringify(body), redirect: "manual",
    });
    const initial = await (await request("state")).json();
    const connected = await post("accounts/imap", {
      provider: "imap", email: "fixture@example.test", password: "synthetic",
      imapHost: "imap.example.test", smtpHost: "smtp.example.test",
    });
    assert.equal(connected.status, 200);
    const progress = await (await request("state")).json();
    assert.ok(progress.syncing);
    assert.ok(progress.accounts.some(account => account.syncStatus === "running" || account.syncStatus === "queued"));
    assert.deepEqual(await (await post("sync")).json(), { errors: [] });
    const delta = await (await request("state?mailCursor=" + encodeURIComponent(initial.mailCursor))).json();
    assert.equal(delta.mailMode, "delta");
    assert.ok(delta.messages.some(message => message.subject === "Synthetic sync"));
    assert.equal(delta.messages.find(message => message.subject === "Synthetic sync").date,
      Date.parse("2026-12-02T12:00:00Z"));
    assert.ok(delta.accounts.some(account => account.email === "fixture@example.test" && !account.credentials));

    const message = "messages/" + encodeURIComponent(id);
    const patch = action => request(message, { method: "PATCH", headers: write.headers, body: JSON.stringify(action) });
    const batch = async (action, owner = accountId) => (await (await post("messages/batch", {
      items: [{ id, accountId: owner }], operation: { action },
    })).json()).results[0].status;
    const current = async () => (await (await request("state")).json()).messages.find(mail => mail.id === id);
    assert.equal(await batch("archive", "stale-account"), "failed");
    assert.equal((await current()).archived, false);
    assert.equal(await batch("read"), "done");
    assert.equal((await current()).unread, false);
    const until = Date.now() + 3_600_000;
    const { undo } = await (await patch({ action: "snooze", until })).json();
    assert.equal((await current()).snoozedUntil, until);
    assert.equal((await post(message + "/undo", { accountId, token: undo.token })).status, 200);
    assert.equal((await current()).snoozedUntil, null);
    assert.equal((await post(message + "/undo", { accountId, token: undo.token })).status, 409);
    assert.equal(await batch("archive"), "done");
    assert.equal((await current()).archived, true);
    assert.equal((await patch({ action: "inbox" })).status, 200);
    assert.equal((await current()).archived, false);
    assert.equal(await batch("trash"), "done");
    assert.equal(await current(), undefined);

    const oauth = await (await post("oauth/google/start")).json();
    const browser = await fetch(origin + oauth.url, { redirect: "manual", signal: AbortSignal.timeout(5000) });
    assert.equal(browser.status, 302);
    const callback = new URL(browser.headers.get("location"));
    assert.equal(callback.origin + callback.pathname, "http://127.0.0.1:32145/api/oauth/google/callback");
    const completed = await fetch(origin + callback.pathname + callback.search, {
      headers: { cookie: browser.headers.get("set-cookie").split(";")[0] },
      signal: AbortSignal.timeout(5000),
    });
    assert.equal(completed.status, 200);
    assert.ok((await (await request("state")).json()).accounts.some(account => account.provider === "gmail"));
  } finally {
    await service.stop();
  }
  assert.equal(await service.closed, 0);
  assert.equal(existsSync(service.directory), false);
  await assert.rejects(request("state"));
});
