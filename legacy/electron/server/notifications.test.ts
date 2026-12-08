import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import type { MailArrival, NotificationMail } from "../shared/notifications.js";
import { defaultNotificationPolicy, isNotificationQuiet, type AccountNotificationPolicy } from "../shared/notification-policy.js";
import type { Mail } from "../shared/types.js";
import type { StoredAccount } from "./store.js";

test("quiet hours follow local wall time with an inclusive start and exclusive end", () => {
  const hours = { start: "22:00", end: "07:00", timeZone: "America/New_York" };
  for (const [time, quiet] of [
    ["2026-01-04T02:59:00Z", false], ["2026-01-04T03:00:00Z", true],
    ["2026-01-04T05:00:00Z", true], ["2026-01-04T12:00:00Z", false],
    ["2026-07-04T02:00:00Z", true], ["2026-07-04T11:00:00Z", false],
  ] as const) assert.equal(isNotificationQuiet(hours, Date.parse(time)), quiet, time);
  const daytime = { start: "09:00", end: "10:00", timeZone: "Asia/Kolkata" };
  assert.equal(isNotificationQuiet(daytime, Date.parse("2026-01-04T03:30:00Z")), true);
  assert.equal(isNotificationQuiet(daytime, Date.parse("2026-01-04T04:30:00Z")), false);
});

test("a background sync reports new unread mail once per run", async (t) => {
  const directory = mkdtempSync(path.join(tmpdir(), "emc2-notifications-"));
  process.env.MAIL_DATA_DIR = directory;
  process.env.MAIL_CONFIG_PATH = path.join(directory, "absent.env");
  process.env.MAIL_DESKTOP_TOKEN = "test-desktop-token";
  process.env.MAIL_DATA_KEY = Buffer.alloc(32, 12).toString("base64");
  process.env.TYPESAFE_API_KEY = "";
  process.env.OPENAI_API_KEY = "";
  const { startServer } = await import("./index.js");
  const { get, put, remove } = await import("./store.js");
  const { runAgentAutomations } = await import("./agent-provider.js");
  const { providers } = await import("./providers.js");
  const { updateMessage } = await import("./mail-actions.js");
  const account = (id: string): StoredAccount => ({
    id,
    email: `${id}@example.com`,
    provider: "imap",
    credentials: {},
  });
  const mail = (a: StoredAccount, id: string, unread = true): Mail => ({
    id: `${a.id}:${id}`,
    accountId: a.id,
    remoteId: id,
    sender: "Synthetic Sender",
    address: "sender@example.com",
    to: a.email,
    subject: "Please review",
    preview: "Synthetic mail",
    body: "Synthetic body",
    date: 1700000000000,
    unread,
    category: "important",
    relevance: 2,
    reason: "Saved sorting",
    archived: false,
    snoozedUntil: null,
  });
  const first = account("a");
  put("account", first.id, first);
  const inbox: Mail[] = [mail(first, "imported")];
  let offline = false;
  t.mock.method(providers.imap, "list", async (a: StoredAccount) => {
    if (offline) throw new Error("Synthetic connection failure");
    return inbox.filter((m) => m.accountId === a.id);
  });
  const notifications: number[] = [];
  const arrivals: NotificationMail[][] = [];
  let changes = 0;
  let onChange: (() => void) | undefined;
  const server = await startServer(
    0,
    undefined,
    () => { changes++; onChange?.(); },
    (count, messages) => { notifications.push(count); arrivals.push(messages); },
  );
  try {
    const address = server.address();
    assert.ok(address && typeof address === "object");
    const origin = `http://127.0.0.1:${address.port}`;
    const headers = {
      "X-Desktop-Token": "test-desktop-token",
      "Content-Type": "application/json",
    };
    const csrf = (
      (await (await fetch(`${origin}/api/state`, { headers })).json()) as {
        csrf: string;
      }
    ).csrf;
    const sync = async () => {
      const response = await fetch(`${origin}/api/sync`, {
        method: "POST",
        headers: { ...headers, "X-CSRF-Token": csrf },
      });
      assert.equal(response.status, 200);
      return (await response.json()) as { errors: string[] };
    };
    // The first run imports the mailbox, so its mail is not news.
    assert.deepEqual((await sync()).errors, []);
    assert.deepEqual(notifications, []);
    inbox.push(mail(first, "new"), mail(first, "read", false), mail(first, "another"));
    offline = true;
    assert.equal((await sync()).errors.length, 1);
    assert.deepEqual(notifications, []);
    offline = false;
    await sync();
    // A second run with nothing new does not repeat the same count.
    await sync();
    assert.deepEqual(notifications, [2]);
    assert.deepEqual(arrivals[0].map((mail) => mail.id), ["a:new", "a:another"]);
    assert.deepEqual(Object.keys(arrivals[0][0]).sort(), ["id", "preview", "sender", "subject"]);
    const state = await (await fetch(`${origin}/api/state`, { headers })).json();
    assert.deepEqual(state.mailArrivals.map((arrival: { sequence: number; mail: NotificationMail }) => [arrival.sequence, arrival.mail.id]), [[1, "a:new"], [2, "a:another"]]);
    assert.ok(changes > 0);
    // An account whose cache starts empty notifies once it has synced.
    const second = account("b");
    put("account", second.id, second);
    inbox.push(mail(second, "first"));
    await sync();
    assert.deepEqual(notifications, [2]);
    inbox.push(mail(second, "second"));
    await sync();
    assert.deepEqual(notifications, [2, 1]);
    // A large accepted batch retains every exact target, including those beyond the first page.
    inbox.push(...Array.from({ length: 300 }, (_, index) => mail(second, `batch-${index}`)));
    await sync();
    assert.deepEqual(notifications, [2, 1, 300]);
    const largeState = await (await fetch(`${origin}/api/state`, { headers })).json();
    assert.equal(largeState.mailArrivals.length, 303);
    assert.equal(largeState.mailArrivals.at(-1).mail.id, "b:batch-299");
    await sync(); assert.deepEqual(notifications, [2, 1, 300]);
    await t.test("delta state carries exact arrivals even when no mail bodies changed", async () => {
      let decryptions = 0;
      const decipher = crypto.createDecipheriv;
      const tracked = t.mock.method(crypto, "createDecipheriv", ((...args: Parameters<typeof decipher>) => { decryptions++; return decipher(...args); }) as typeof decipher);
      syncBuiltinESMExports();
      const response = await fetch(`${origin}/api/state?mailCursor=${encodeURIComponent(largeState.mailCursor)}`, { headers });
      assert.equal(response.status, 200);
      const delta = await response.json();
      assert.equal(delta.mailMode, "delta");
      assert.deepEqual(delta.messages, []);
      assert.deepEqual(delta.mailArrivals, largeState.mailArrivals);
      tracked.mock.restore(); syncBuiltinESMExports();
      assert.ok(decryptions < 20, `Status must not decrypt 303 arrival bodies: ${decryptions}`);
    });
    const snapshot = async () => {
      const response = await fetch(`${origin}/api/state`, { headers });
      assert.equal(response.status, 200);
      return await response.json() as { unreadArrivals: number; mailArrivals: MailArrival[]; messages: Mail[] };
    };
    const surviving = state.mailArrivals as MailArrival[];
    await t.test("disconnect prunes removed account details without renumbering surviving arrivals", async () => {
      const response = await fetch(`${origin}/api/accounts/b`, {
        method: "DELETE", headers: { ...headers, "X-CSRF-Token": csrf },
      });
      assert.equal(response.status, 200);
      const after = await snapshot();
      assert.equal(after.unreadArrivals, 303);
      assert.ok(after.messages.every((mail) => mail.accountId !== "b"));
      assert.deepEqual(after.mailArrivals, surviving);
      const delta = await (await fetch(`${origin}/api/state?mailCursor=${encodeURIComponent(largeState.mailCursor)}`, { headers })).json();
      assert.equal(delta.mailMode, "delta");
      assert.ok(delta.removedMailIds.includes("b:batch-299"));
      assert.deepEqual(delta.mailArrivals, surviving);
    });
    let rejectTrash = true;
    const trashed: string[] = [];
    t.mock.method(providers.imap, "update", async (_account: StoredAccount, message: Mail, action: string) => {
      assert.equal(action, "trash");
      if (rejectTrash) throw Error("Synthetic Trash failure");
      trashed.push(message.id);
      inbox.splice(inbox.findIndex((mail) => mail.id === message.id), 1);
    });
    await t.test("failed Trash retains its arrival; successful API Trash prunes only its exact record", async () => {
      await assert.rejects(updateMessage("a:new", { action: "trash" }), /Synthetic Trash failure/);
      assert.ok((await snapshot()).mailArrivals.some((arrival) => arrival.mail.id === "a:new"));
      rejectTrash = false;
      const response = await fetch(`${origin}/api/messages/a%3Anew`, {
        method: "PATCH", headers: { ...headers, "X-CSRF-Token": csrf }, body: JSON.stringify({ action: "trash" }),
      });
      assert.equal(response.status, 200);
      const after = await snapshot();
      assert.equal(after.unreadArrivals, 303);
      assert.ok(after.messages.every((mail) => mail.id !== "a:new"));
      assert.deepEqual(after.mailArrivals, surviving.slice(1));
    });
    await t.test("shared Trash prunes arrivals and later sync keeps the cumulative sequence", async () => {
      await updateMessage("a:another", { action: "trash" });
      const after = await snapshot();
      assert.equal(after.unreadArrivals, 303);
      assert.deepEqual(after.mailArrivals, []);
      assert.deepEqual(trashed, ["a:new", "a:another"]);
      inbox.push(mail(first, "later"));
      await sync();
      const later = await snapshot();
      assert.equal(later.unreadArrivals, 304);
      assert.deepEqual(later.mailArrivals.map(({ sequence, mail }) => [sequence, mail.id]), [[304, "a:later"]]);
      await sync();
      assert.deepEqual((await snapshot()).mailArrivals, later.mailArrivals);
    });
    await t.test("account policies immediately gate both notification paths without changing mail or errors", async (t) => {
      put("account", second.id, { ...second, hasSynced: true });
      const update = (id: string, policy: AccountNotificationPolicy) => fetch(`${origin}/api/accounts/${id}/notification-policy`, {
        method: "PUT", headers: { ...headers, "X-CSRF-Token": csrf }, body: JSON.stringify(policy),
      });
      const policy = {
        ...defaultNotificationPolicy, mode: "attention" as const,
        quietHours: { start: "22:00", end: "07:00", timeZone: "America/New_York" },
        senders: ["Priority@EXAMPLE.test"], threads: [{ kind: "message" as const, id: "<priority@example.test>" }],
      };
      const saved = await update(first.id, policy);
      assert.equal(saved.status, 200);
      const persisted = { ...policy, senders: ["priority@example.test"] };
      assert.deepEqual(await saved.json(), persisted);
      assert.deepEqual(await (await fetch(`${origin}/api/accounts/b/notification-policy`, { headers })).json(), defaultNotificationPolicy);
      assert.equal((await update(second.id, { ...policy, mode: "off" })).status, 200);
      const patched = await fetch(`${origin}/api/accounts/b/notification-policy`, {
        method: "PATCH", headers: { ...headers, "X-CSRF-Token": csrf }, body: JSON.stringify({ quietHours: null }),
      });
      assert.equal(patched.status, 200);
      assert.deepEqual(await patched.json(), { ...persisted, mode: "off", quietHours: null });
      assert.equal((await update(first.id, { ...policy, quietHours: { ...policy.quietHours, timeZone: "Not/AZone" } })).status, 400);
      const reopened = execFileSync(process.execPath, ["--import", "tsx", "--input-type=module", "-e",
        'const store = await import("./legacy/electron/server/store.ts"); console.log(JSON.stringify(store.get("notificationPolicy","a"))); store.closeStore();'],
      { encoding: "utf8" });
      assert.deepEqual(JSON.parse(reopened), persisted);

      t.mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-01-04T03:00:00Z") });
      const promo = (owner: StoredAccount, id: string, fields: Partial<Mail> = {}) =>
        ({ ...mail(owner, id), subject: "Winter sale", labelIds: ["CATEGORY_PROMOTIONS"], ...fields });
      inbox.push(mail(first, "quiet-primary"),
        promo(first, "sender-exception", { address: "Priority@example.test" }),
        promo(first, "thread-exception", { references: ["<priority@example.test>"] }),
        promo(second, "off-exception", { address: "Priority@example.test" }));
      assert.deepEqual((await sync()).errors, []);
      assert.deepEqual(arrivals.at(-1)?.map(({ id }) => id), ["a:sender-exception", "a:thread-exception"]);
      const quiet = await snapshot();
      assert.equal(quiet.unreadArrivals, 306);
      assert.deepEqual(quiet.mailArrivals.slice(-2).map(({ mail }) => mail.id), ["a:sender-exception", "a:thread-exception"]);
      assert.ok(quiet.messages.some(({ id, unread }) => id === "a:quiet-primary" && unread));
      assert.ok(quiet.messages.some(({ id, unread }) => id === "b:off-exception" && unread));

      t.mock.timers.setTime(Date.parse("2026-01-04T12:00:00Z"));
      assert.equal((await update(second.id, defaultNotificationPolicy)).status, 200);
      inbox.push(mail(first, "attention-primary"), promo(first, "attention-promo"), promo(second, "all-promo"));
      assert.deepEqual((await sync()).errors, []);
      assert.deepEqual(arrivals.at(-1)?.map(({ id }) => id).sort(), ["a:attention-primary", "b:all-promo"]);
      assert.equal((await snapshot()).unreadArrivals, 308);
      offline = true;
      assert.equal((await sync()).errors.length, 2);
      assert.equal((await snapshot()).unreadArrivals, 308);
    });
    await t.test("a muted arrival still reaches enabled reply automation", async () => {
      const agentId = "synthetic-agent";
      put("agent", agentId, { id: agentId, name: "Synthetic agent", accountIds: [second.id], tools: ["read_email", "propose_draft"], token: "synthetic-token", createdAt: 1 });
      put("agentAutomation", agentId, { agentId, enabled: true, scope: "all", instruction: "", dailyLimit: 5, revision: "synthetic-revision" });
      put("notificationPolicy", second.id, { ...defaultNotificationPolicy, mode: "off" });
      offline = false;
      inbox.push(mail(second, "muted-automation"));
      const before = notifications.length;
      try {
        assert.deepEqual((await sync()).errors, []);
        await runAgentAutomations([]);
        assert.equal(notifications.length, before);
        assert.equal(get("agentAutomation", agentId)?.lastResult, "Save a provider key to run automatically.");
      } finally {
        remove("agentAutomation", agentId);
        remove("agent", agentId);
      }
    });
    await t.test("quiet hours suppress an arrival when another account delays publication", async (t) => {
      const quietStart = Date.parse("2026-01-04T22:00:00Z");
      t.mock.timers.enable({ apis: ["Date"], now: quietStart - 1 });
      put("account", first.id, { ...first, hasSynced: true, error: "Previous synthetic error" });
      put("notificationPolicy", first.id, {
        ...defaultNotificationPolicy, quietHours: { start: "22:00", end: "07:00", timeZone: "UTC" },
      });
      put("notificationPolicy", second.id, defaultNotificationPolicy);
      inbox.push(mail(first, "at-quiet-start"), mail(second, "not-muted"));
      let finish!: () => void;
      let release!: () => void;
      const finished = new Promise<void>((resolve) => { finish = resolve; });
      const blocked = new Promise<void>((resolve) => { release = resolve; });
      onChange = () => { if (!get("account", first.id)?.error) finish(); };
      t.mock.method(providers.imap, "list", async (a: StoredAccount) => {
        if (a.id === second.id) await blocked;
        return inbox.filter((m) => m.accountId === a.id);
      });
      const before = (await snapshot()).unreadArrivals;
      const running = sync();
      try {
        await Promise.race([finished, running.then(() => assert.fail("The other account should still be syncing"))]);
        assert.equal((await snapshot()).unreadArrivals, before);
        t.mock.timers.setTime(quietStart);
      } finally {
        onChange = undefined;
        release();
        await running;
      }
      assert.deepEqual(arrivals.at(-1)?.map(({ id }) => id), ["b:not-muted"]);
      const published = await snapshot();
      assert.equal(published.unreadArrivals, before + 1);
      assert.equal(published.mailArrivals.at(-1)?.mail.id, "b:not-muted");
      assert.ok(published.messages.some(({ id, unread }) => id === "a:at-quiet-start" && unread));
    });
  } finally {
    await new Promise<void>((resolve, reject) =>
      server.close((error) => (error ? reject(error) : resolve())),
    );
  }
});
