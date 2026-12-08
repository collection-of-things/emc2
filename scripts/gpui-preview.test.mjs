import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { execFile, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { request as httpRequest } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { previewTrayEnvironment, profileTrustEnvironment, startPreviewService } from "../desktop/gpui-prototype/preview.mjs";
import { waitForTrayStop } from "../desktop/gpui-prototype/service-control.mjs";

test("the preview tray forwards only valid appearance overrides in both launch modes", () => {
  for (const existing of [false, true]) {
    for (const appearance of ["light", "dark", "invalid", "", undefined]) {
      const actual = previewTrayEnvironment({
        PATH: "fixture-bin",
        EMC2_GPUI_APPEARANCE: appearance,
        NODE_USE_SYSTEM_CA: "1",
        NODE_OPTIONS: "--require fixture.js",
        MAIL_DATA_KEY: "not-inherited",
        MAIL_DESKTOP_TOKEN: "not-inherited",
      }, existing);
      assert.deepEqual(actual, {
        PATH: "fixture-bin",
        ...(existing ? { NODE_USE_SYSTEM_CA: "1" } : {}),
        ...(["light", "dark"].includes(appearance) ? { EMC2_GPUI_APPEARANCE: appearance } : {}),
      });
    }
  }
});

test("the profile launcher forwards custom CA trust without inheriting unrelated variables", () => {
  assert.deepEqual(profileTrustEnvironment({
    node_extra_ca_certs: "fixture-root.pem",
    SSL_CERT_FILE: "fixture-ca.pem",
    NODE_USE_SYSTEM_CA: "1",
    NODE_TLS_REJECT_UNAUTHORIZED: "0",
    NODE_OPTIONS: "--require fixture.js",
    HTTPS_PROXY: "https://proxy.example.test",
    MAIL_DATA_KEY: "not-inherited",
  }), {
    NODE_EXTRA_CA_CERTS: path.resolve("fixture-root.pem"),
    SSL_CERT_FILE: path.resolve("fixture-ca.pem"),
    NODE_USE_SYSTEM_CA: "1",
  });
});

test("the resident tray worker requests recovery sync every five minutes until shutdown", async t => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const stop = Promise.withResolvers();
  let attempts = 0;
  const running = waitForTrayStop(stop.promise, {
    async syncMail() {
      attempts++;
      return { errors: [] };
    },
  });
  t.mock.timers.tick(299_999);
  assert.equal(attempts, 0);
  t.mock.timers.tick(1);
  assert.equal(attempts, 1);
  t.mock.timers.tick(300_000);
  assert.equal(attempts, 2);
  stop.resolve();
  await running;
  t.mock.timers.tick(300_000);
  assert.equal(attempts, 2, "draining must not admit another periodic sync");
});

test("the tray worker rotates window auth and holds pending Outbox mail on drain", { timeout: 45_000 }, async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "emc2-tray-service-"));
  const key = randomBytes(32).toString("base64");
  const initial = randomBytes(32).toString("hex");
  const worker = fileURLToPath(new URL("../desktop/gpui-prototype/preview-service.mjs", import.meta.url));
  const launch = token => {
    const child = spawn(process.execPath, ["--import", import.meta.resolve("tsx"), worker, directory], {
      cwd: directory,
      env: { ...process.env, MAIL_DESKTOP_TOKEN: token },
      stdio: ["pipe", "pipe", "inherit"],
    });
    const exited = once(child, "exit");
    const lines = createInterface({ input: child.stdout });
    const next = async prefix => {
      for (;;) {
        const [line] = await Promise.race([
          once(lines, "line", { signal: AbortSignal.timeout(10_000) }),
          exited.then(() => { throw new Error("The tray worker exited before replying."); }),
        ]);
        if (line.startsWith(prefix)) return line.slice(prefix.length);
      }
    };
    const ready = next("PROFILE_READY ").then(JSON.parse);
    child.stdin.write(key + "\n");
    const stop = async () => {
      child.stdin.end();
      try { return await exited; } finally { lines.close(); }
    };
    return { child, next, ready, stop };
  };
  const first = launch(initial);
  let restart;
  try {
    const { port } = await first.ready;
    const windowToken = randomBytes(32).toString("hex");
    const authorized = first.next("PROFILE_SESSION");
    first.child.stdin.write(`SESSION ${windowToken}\n`);
    await authorized;
    const request = (route, token = windowToken, options = {}) => fetch(`http://127.0.0.1:${port}/api/${route}`, {
      ...options, headers: { "X-Desktop-Token": token, ...options.headers }, signal: AbortSignal.timeout(5_000),
    });
    assert.equal((await request("state", initial)).status, 403);
    const { accounts, csrf } = await (await request("state")).json();
    const accountId = accounts[0].id;
    const content = { to: ["fixture@example.test"], subject: "Hold on quit", body: "Synthetic" };
    const post = (route, body) => request(route, windowToken, {
      method: "POST", headers: { "X-CSRF-Token": csrf, "Content-Type": "application/json" }, body: JSON.stringify(body),
    });
    const queue = async (message = content) => {
      const draftResponse = await post(`accounts/${accountId}/drafts`, message);
      assert.equal(draftResponse.status, 201);
      const draft = await draftResponse.json();
      const queued = await post("send", {
        sourceDraftId: draft.id, sourceRevision: draft.revision, scheduleAt: Date.now() + 3_600_000,
        payload: { ...message, accountId },
      });
      assert.equal(queued.status, 202);
      const { entry } = await queued.json();
      assert.equal(entry.state, "pending");
      assert.equal(entry.review, false);
      return entry;
    };
    const entry = await queue();
    const edited = await queue();
    const discarded = await queue();
    const rejected = await queue({ ...content, to: ["rejected@example.test"] });
    const reopened = randomBytes(32).toString("hex");
    const acknowledged = first.next("PROFILE_SESSION");
    first.child.stdin.write(`REVOKE ${randomBytes(32).toString("hex")}\nSESSION ${reopened}\n`);
    await acknowledged;
    assert.equal((await request("state", windowToken)).status, 403);
    assert.equal((await request("state", reopened)).status, 200);
    assert.deepEqual(await first.stop(), [0, null]);
    const store = new URL("../legacy/electron/server/store.ts", import.meta.url).href;
    const { stdout } = await promisify(execFile)(process.execPath,
      ["--import", import.meta.resolve("tsx"), "--input-type=module", "-e",
        `const { get, closeStore } = await import(${JSON.stringify(store)});
         const { state, review } = get("outbox", process.argv[1]);
         console.log(JSON.stringify({ state, review })); closeStore();`, entry.id],
      { env: { ...process.env, MAIL_DATA_DIR: path.join(directory, "mail"), MAIL_DATA_KEY: key }, timeout: 10_000 });
    assert.deepEqual(JSON.parse(stdout), { state: "pending", review: true });
    const token = randomBytes(32).toString("hex");
    restart = launch(token);
    const { port: restartedPort } = await restart.ready;
    const read = route => fetch(`http://127.0.0.1:${restartedPort}/api/${route}`, {
      headers: { "X-Desktop-Token": token }, signal: AbortSignal.timeout(5_000),
    });
    const session = await (await read("state")).json();
    const act = (route, method = "POST") => fetch(`http://127.0.0.1:${restartedPort}/api/outbox/${route}`, {
      method, headers: { "X-Desktop-Token": token, "X-CSRF-Token": session.csrf, "Content-Type": "application/json" },
      body: "{}", signal: AbortSignal.timeout(5_000),
    });
    const held = await (await read("outbox")).json();
    for (const item of [entry, edited, discarded, rejected]) {
      assert.ok(held.some(row => row.id === item.id && row.state === "pending" && row.review));
    }
    assert.equal((await act(`${entry.id}/send`)).status, 200);
    const restored = await act(`${edited.id}/edit`);
    assert.equal(restored.status, 200);
    assert.equal((await restored.json()).id, edited.sourceDraftId);
    assert.equal((await act(discarded.id, "DELETE")).status, 200);
    assert.equal((await act(`${rejected.id}/send`)).status, 200);
    const resolved = await (await read("outbox")).json();
    assert.ok(resolved.some(row => row.id === entry.id && row.state === "sent"));
    assert.ok(resolved.every(row => row.id !== edited.id && row.id !== discarded.id));
    assert.ok(resolved.some(row => row.id === rejected.id && row.state === "failed"));
    assert.equal((await act(`${rejected.id}/send`)).status, 400);
    const recovered = await act(`${rejected.id}/edit`);
    assert.equal(recovered.status, 200);
    assert.equal((await recovered.json()).id, rejected.sourceDraftId);
  } finally {
    if (restart) await restart.stop();
    if (first.child.exitCode === null) await first.stop();
    await rm(directory, { recursive: true, force: true });
  }
});

test("the preview uses an isolated encrypted profile and the desktop HTTP session", { timeout: 45_000 }, async t => {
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
    const search = await (await request("messages/search?" + new URLSearchParams({ query: "GPUI" }))).json();
    assert.ok(search.matches.some(match => match.kind === "mail" && match.id === id && match.accountId === accountId));
    assert.equal((await patch({ action: "pin" })).status, 200);
    assert.equal((await current()).pinned, true);
    assert.equal((await patch({ action: "unpin" })).status, 200);
    const forwarded = await post(message + "/forward");
    assert.equal(forwarded.status, 201);
    assert.match((await forwarded.json()).body, /Forwarded message/);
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
    assert.equal(callback.origin + callback.pathname, origin + "/api/oauth/google/callback");
    const completed = await fetch(callback, {
      headers: { cookie: browser.headers.get("set-cookie").split(";")[0] },
      signal: AbortSignal.timeout(5000),
    });
    assert.equal(completed.status, 200);
    assert.ok((await (await request("state")).json()).accounts.some(account => account.provider === "gmail"));
    await post("sync");
    assert.equal((await (await request("state")).json()).syncing, false);

    const drafts = `accounts/${accountId}/drafts`;
    const upload = await request(`accounts/${accountId}/attachments?filename=fixture.txt&contentType=text%2Fplain`, {
      method: "POST", headers: { "X-CSRF-Token": csrf, "Content-Type": "application/octet-stream" },
      body: "synthetic attachment",
    });
    assert.equal(upload.status, 201);
    const rich = { to: ["fixture@example.test"], cc: ["cc@example.test"], bcc: ["bcc@example.test"],
      subject: "Formatted fixture", body: "1. one\n2. two\n<&",
      html: "<ol><li>one</li><li>two</li></ol>&lt;&amp;", attachments: [await upload.json()] };
    const richDraftResult = await post(drafts, rich);
    assert.equal(richDraftResult.status, 201);
    const richDraft = await richDraftResult.json();
    const scheduled = await post("send", {
      sourceDraftId: richDraft.id, sourceRevision: richDraft.revision, scheduleAt: Date.now() + 3_600_000,
      payload: { ...rich, accountId },
    });
    assert.equal(scheduled.status, 202);
    const { entry } = await scheduled.json();
    const at = Date.now() + 7_200_000;
    assert.equal((await post(`outbox/${entry.id}/reschedule`, { at })).status, 200);
    assert.equal((await (await request("outbox")).json()).find(item => item.id === entry.id).scheduledFor, at);
    assert.equal((await request(`outbox/${entry.id}`, { method: "DELETE", headers: write.headers, body: "{}" })).status, 200);
    const dueDraft = await (await post(drafts, rich)).json();
    const dueResponse = await post("send", {
      sourceDraftId: dueDraft.id, sourceRevision: dueDraft.revision, scheduleAt: Date.now() + 600,
      payload: { ...rich, accountId },
    });
    assert.equal(dueResponse.status, 202);
    const due = (await dueResponse.json()).entry;
    await t.test("the preview dispatches a synthetic scheduled message at its deadline", async () => {
      const deadline = Date.now() + 4_000;
      let status;
      do {
        status = (await (await request("outbox")).json()).find(item => item.id === due.id);
        if (status?.state === "sent" || status?.review) break;
        await new Promise(resolve => setTimeout(resolve, 100));
      } while (Date.now() < deadline);
      assert.equal(status?.state, "sent", "a synthetic scheduled send must not remain pending for review");
    });
    const content = { to: ["sent-copy-warning@example.test"], subject: "Draft fixture", body: "Synthetic text" };
    const created = await post(drafts, content);
    assert.equal(created.status, 201);
    const draft = await created.json();
    const draftPath = `${drafts}/${draft.id}`;
    const edited = { ...content, subject: "Updated draft fixture" };
    const save = () => request(draftPath, { method: "PUT", headers: write.headers,
      body: JSON.stringify({ ...edited, revision: draft.revision }) });
    assert.equal((await save()).status, 200);
    assert.equal((await save()).status, 409);
    const saved = await (await request(draftPath)).json();
    assert.equal(saved.subject, edited.subject);
    assert.equal(saved.revision, draft.revision + 1);
    const queue = (saved, content) => post("send", {
      sourceDraftId: saved.id, sourceRevision: saved.revision, payload: { ...content, accountId },
    });
    assert.notEqual((await queue(draft, content)).status, 202);
    const enqueue = async (draft, payload) => {
      const response = await queue(draft, payload);
      assert.equal(response.status, 202);
      const { entry, queued } = await response.json();
      assert.equal(queued, true);
      assert.equal(entry.state, "pending");
      return entry.id;
    };
    const undoneDraft = await (await post(drafts, content)).json();
    const undoId = await enqueue(undoneDraft, content);
    const undoSend = await post(`outbox/${undoId}/edit`, {});
    assert.equal(undoSend.status, 200);
    const restored = await undoSend.json();
    assert.equal(restored.id, undoneDraft.id);
    assert.equal(restored.revision, undoneDraft.revision + 1);
    assert.equal(restored.body, content.body);
    assert.equal((await (await request("outbox")).json()).some(item => item.id === undoId), false);
    const delivered = await enqueue(saved, edited);
    const uncertain = { ...content, to: ["unknown@example.test"] };
    const uncertainDraft = await (await post(drafts, uncertain)).json();
    const unknown = await enqueue(uncertainDraft, uncertain);
    await t.test("the synthetic Outbox preserves delivery outcomes", async () => {
      const deadline = Date.now() + 15_000;
      while (Date.now() < deadline) {
        const entries = await (await request("outbox")).json();
        const sent = entries.find(item => item.id === delivered);
        const interrupted = entries.find(item => item.id === unknown);
        if (sent?.state === "sent" && interrupted?.state === "unknown") {
          assert.match(sent.warning, /Sent copy failed.*Do not resend/);
          assert.equal((await request(draftPath)).status, 404);
          assert.equal((await (await request(`${drafts}/${uncertainDraft.id}`)).json()).sendUnknown, true);
          const repeat = await queue(uncertainDraft, uncertain);
          assert.equal((await repeat.json()).entry.state, "unknown");
          return;
        }
        await new Promise(resolve => setTimeout(resolve, 200));
      }
      assert.fail("Synthetic delivery outcomes did not settle.");
    });
  } finally {
    await service.stop();
  }
  assert.equal(await service.closed, 0);
  assert.equal(existsSync(service.directory), false);
  await assert.rejects(request("state"));
});
