import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import type { Mail, StateResponse } from "../shared/types.js";
import type { ReplyReminder } from "../shared/reply-reminders.js";
import { quietImapWatch } from "./imap-watch-fixture.js";

test("account-scoped reminders survive restart and clear only on later cached reply evidence", async () => {
  const directory = mkdtempSync(path.join(tmpdir(), "emc2-reminders-"));
  process.env.MAIL_DATA_DIR = directory;
  process.env.MAIL_CONFIG_PATH = path.join(directory, "absent.env");
  process.env.MAIL_DESKTOP_TOKEN = "synthetic-reminders-desktop";
  process.env.MAIL_DATA_KEY = Buffer.alloc(32, 39).toString("base64");
  const { put, remove, closeStore } = await import("./store.js");
  const { startServer } = await import("./index.js");
  const { Outbox } = await import("./outbox.js");
  const { createDraft } = await import("./drafts.js");
  const now = Date.now();
  const mail: Mail = {
    id: "imap:sent", accountId: "imap", remoteId: "sent", direction: "sent", messageId: "<sent@example.test>",
    sender: "Me", address: "imap@example.test", to: "team@example.test", subject: "Review request",
    date: now - 10000, preview: "", body: "Synthetic review", unread: false, category: "important", relevance: 2,
    reason: "", archived: false, snoozedUntil: null,
  };
  for (const provider of ["imap", "gmail"] as const) put("account", provider, { id: provider, email: `${provider}@example.test`, provider, credentials: {} });
  const gmail: Mail = { ...mail, id: "gmail:sent", accountId: "gmail", threadId: "thread", messageId: undefined };
  const missing: Mail = { ...mail, id: "imap:missing", messageId: undefined };
  for (const item of [mail, gmail, missing]) put("mail", item.id, item);
  const server = await startServer(0, undefined, undefined, undefined, quietImapWatch, async () => "same-history");
  const address = server.address();
  assert.ok(address && typeof address === "object");
  const base = `http://127.0.0.1:${address.port}/api`;
  const headers: Record<string, string> = { "X-Desktop-Token": "synthetic-reminders-desktop", "Content-Type": "application/json" };
  const request = (route: string, method = "GET", body?: object) => fetch(base + route, { method, headers, body: body && JSON.stringify(body) });
  const state = async (): Promise<StateResponse> => {
    const response = await request("/state");
    assert.equal(response.status, 200);
    return response.json();
  };
  const at = now + 60_000;
  try {
    headers["X-CSRF-Token"] = (await state()).csrf;
    assert.equal((await request("/reply-reminders/preferences", "PUT", { time: "14:30", weekdaysOnly: true })).status, 200);
    const add = async (item: Mail) => {
      const response = await request(`/reply-reminders/sent/${item.id}`, "PUT", { at });
      assert.equal(response.status, 200);
      return response.json() as Promise<ReplyReminder>;
    };
    const imapReminder = await add(mail);
    const gmailReminder = await add(gmail);
    const unknown = await add(missing);
    assert.equal((await add(mail)).id, imapReminder.id);
    assert.equal((await request(`/reply-reminders/${imapReminder.id}`, "PATCH", { at: at + 1000 })).status, 200);
    const received: Mail = { ...mail, id: "imap:reply", direction: "received", sender: "Review Team", address: "team@example.test",
      date: mail.date + 1000, inReplyTo: mail.messageId, messageId: "<reply@example.test>" };
    for (const item of [
      { ...received, id: "imap:self", address: "GMAIL@example.test", messageId: "<self@example.test>" },
      { ...received, id: "imap:outgoing", direction: "sent" as const, messageId: "<outgoing@example.test>" },
      { ...received, id: "imap:old", date: mail.date - 1000, messageId: "<duplicate@example.test>" },
      { ...received, id: "imap:dupe", messageId: "<duplicate@example.test>" },
      { ...received, id: "gmail:other", accountId: "gmail" },
    ]) put("mail", item.id, item);
    const before = await state();
    assert.deepEqual(before.replyReminderPreferences, { time: "14:30", weekdaysOnly: true });
    assert.equal(before.replyReminders?.find(item => item.id === imapReminder.id)?.dueAt, at + 1000);
    assert.ok(before.replyReminders?.every(item => !item.reply));

    put("mail", received.id, received);
    put("mail", "imap:reply-copy", { ...received, id: "imap:reply-copy", date: received.date + 1 });
    put("mail", "gmail:reply", { ...received, id: "gmail:reply", accountId: "gmail", threadId: gmail.threadId, inReplyTo: undefined });
    const after = (await state()).replyReminders!;
    assert.deepEqual(after.find(item => item.id === imapReminder.id)?.reply, { id: received.id, address: received.address, date: received.date });
    assert.equal(after.find(item => item.id === gmailReminder.id)?.reply?.id, "gmail:reply");
    assert.equal(after.find(item => item.id === unknown.id)?.reply, undefined);
    remove("mail", received.id);
    assert.equal((await state()).replyReminders?.find(item => item.id === imapReminder.id)?.reply?.id, received.id);
    assert.equal((await request(`/reply-reminders/${unknown.id}`, "DELETE")).status, 200);

    const content = { to: ["team@example.test"], subject: "Composed reminder", body: "Synthetic", replyReminderAt: at };
    const draft = createDraft("imap", content);
    const input = { payload: { ...content, accountId: draft.accountId }, sourceDraftId: draft.id, sourceRevision: draft.revision };
    let deliveredId: string | undefined;
    const box = new Outbox(() => {}, () => now, async (_input, _before, messageId) => {
      deliveredId = messageId; return { ok: true, warning: "Synthetic Sent-copy warning." };
    });
    const queued = box.enqueue(input);
    assert.equal((await state()).replyReminders?.length, 2, "enqueue is not delivery");
    await box.submit(queued.id);
    assert.equal((await state()).replyReminders?.find(item => item.id === queued.id)?.source.messageId, deliveredId);
    assert.match(deliveredId!, /^<.+@emc2\.local>$/);
    const reopened = spawnSync(process.execPath, ["--import", "tsx", "--input-type=module", "-e", `
      const { all, closeStore } = await import('./legacy/electron/server/store.ts');
      console.log(JSON.stringify(all('replyReminder')));
      closeStore();
    `], { encoding: "utf8", timeout: 15000 });
    assert.equal(reopened.status, 0, reopened.stderr);
    const persisted = JSON.parse(reopened.stdout) as ReplyReminder[];
    assert.equal(persisted.find(item => item.id === imapReminder.id)?.reply?.id, received.id);
    assert.equal(persisted.find(item => item.id === queued.id)?.dueAt, at);
    assert.ok(!persisted.some(item => item.id === unknown.id));
  } finally {
    await new Promise<void>(resolve => server.close(() => resolve()));
    closeStore();
    rmSync(directory, { recursive: true, force: true });
  }
});
