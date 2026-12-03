import assert from "node:assert/strict";
import { existsSync } from "node:fs";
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
  } finally {
    await service.stop();
  }
  assert.equal(await service.closed, 0);
  assert.equal(existsSync(service.directory), false);
  await assert.rejects(request("state"));
});
