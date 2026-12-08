import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { setTimeout } from "node:timers/promises";
import { test } from "node:test";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import express from "express";
import { ImapFlow } from "imapflow";
import { replyRecipients } from "../src/compose/recipients.js";
import { filterMail } from "../src/mail-ui.js";
import type { HistoryPage, Incoming } from "./providers.js";
import type { HistoryFolder, HistoryImportStatus } from "../shared/history-import.js";
import { rawMailLimit } from "./mime-limits.js";

test("history checkpoints keep committed mail across partial failures, interruption and restart", async (t) => {
  const directory = mkdtempSync(path.join(tmpdir(), "emc2-history-import-"));
  process.env.MAIL_DATA_DIR = directory;
  process.env.MAIL_DATA_KEY = Buffer.alloc(32, 12).toString("base64");
  process.env.MAIL_DESKTOP_TOKEN = "synthetic-token";
  process.env.MAIL_CONFIG_PATH = path.join(directory, "absent.env");
  process.env.TYPESAFE_API_KEY = "";
  const { closeStore, get, mailSummaryChanges, put, remove } = await import("./store.js");
  const { HistoryImports } = await import("./history-import.js");
  const { quiesceMailWork, resumeMailWork } = await import("./mail-actions.js");
  const { syncMail } = await import("./index.js");
  const { providers } = await import("./providers.js");
  const a = { id: "a", provider: "imap" as const, email: "owner@example.test", credentials: {} };
  const mail = (id: string, messageId = id): Incoming => ({
    id: `a:${id}`, remoteId: id, accountId: "a", sender: "Sender", address: "sender@example.test", to: a.email,
    subject: "History", body: "", preview: "", date: 1, unread: false, messageId,
  });
  const cache = (id: string, messageId?: string) => put("mail", `a:${id}`, {
    ...mail(id, messageId), category: "important", relevance: 3, reason: "", archived: false, snoozedUntil: null, pinned: true,
  });
  const cursor = { kind: "imap" as const, path: "Archive", uidValidity: "9", throughUid: 25 };
  let announce!: () => void;
  const held = new Promise<void>(resolve => { announce = resolve; });
  let release!: (page: HistoryPage) => void;
  const waiting = new Promise<HistoryPage>(resolve => { release = resolve; });
  let resumed = 0;
  let invalidPage = true;
  const first = new HistoryImports(() => {}, async (_account, folder, saved) => {
    if (folder === "sent") { announce(); return waiting; }
    if (!saved) return { examined: 10, skippedOversized: 1, messages: [mail("archive-1")], next: cursor };
    assert.deepEqual(saved, cursor);
    if (invalidPage) return { examined: 2, messages: [mail("rolled-back"), { ...mail("bad"), date: 1n as unknown as number }] };
    resumed++;
    return { examined: 10, skippedOversized: 2, messages: [mail("other-folder", "inbox-message"), mail("archive-1"), mail("archive-2")] };
  });
  const waitFor = async (jobs: InstanceType<typeof HistoryImports>, folder: HistoryFolder, status: HistoryImportStatus, account: import("./store.js").StoredAccount = a) => {
    for (let index = 0; index < 100; index++) {
      const progress = jobs.status(account).find(item => item.folder === folder)!;
      if (progress.status === status) return progress;
      await setTimeout(10);
    }
    assert.fail(`${folder} did not become ${status}`);
  };
  t.after(async () => {
    first.suspend();
    release({ examined: 0, messages: [] });
    await quiesceMailWork(2000);
    resumeMailWork();
    closeStore();
    rmSync(directory, { recursive: true, force: true });
  });
  put("account", a.id, a);
  first.resume();
  const outlook = { ...a, id: "outlook", provider: "microsoft" as const };
  const unsupported = first.status(outlook);
  assert.deepEqual(unsupported.map(folder => folder.status), ["unavailable", "unavailable"]);
  assert.match(unsupported[0].explanation ?? "", /Outlook and Microsoft 365/);
  assert.deepEqual(first.act(outlook, "sent", "start"), unsupported[0]);
  assert.equal(get("historyImport", "outlook:sent"), undefined);
  first.act(a, "archive", "start");
  const failed = await waitFor(first, "archive", "failed");
  assert.deepEqual([failed.examined, failed.imported], [10, 1]);
  assert.ok(get("mail", "a:archive-1"));
  assert.equal(get("mail", "a:rolled-back"), undefined, "failed page is entirely rolled back");
  assert.deepEqual(get("historyImport", "a:archive")?.cursor, cursor);

  await t.test("Sent uses its own IMAP record in either import order and never promotes matching incoming mail", async (t) => {
    const { mountWorkspace } = await import("./workspace.js");
    const gmailImap = { ...a, id: "gmail-imap", provider: "gmail-imap" as const };
    const sentUid = 7;
    let uid = sentUid;
    let oversized = false;
    const messageId = "<shared@example.test>";
    const sentId = `${gmailImap.id}:sent:${Buffer.from("Sent").toString("base64url")}:10:${sentUid}`;
    const archiveId = `${gmailImap.id}:mailbox:${Buffer.from("All").toString("base64url")}:10:${sentUid}`;
    const inboxId = `${gmailImap.id}:11:8`;
    const recipient = "recipient@example.test";
    const readPaths: string[] = [];
    t.mock.method(ImapFlow.prototype, "connect", async function (this: ImapFlow) { this.usable = true; });
    t.mock.method(ImapFlow.prototype, "logout", async () => {});
    t.mock.method(ImapFlow.prototype, "list", async () => [
      { path: "Sent", flags: new Set(["\\Sent"]) }, { path: "All", flags: new Set(["\\All"]) },
    ]);
    t.mock.method(ImapFlow.prototype, "getMailboxLock", async function (this: ImapFlow, path: string, options: unknown) {
      assert.deepEqual(options, { readOnly: true });
      this.mailbox = { path, delimiter: "/", flags: new Set(), exists: 1, uidValidity: 10n, uidNext: uid + 1 };
      return { release() {} };
    });
    t.mock.method(ImapFlow.prototype, "fetch", async function* (this: ImapFlow, _range: string, query: { envelope?: boolean; source?: unknown }) {
      if (query.envelope) { yield { uid, envelope: { messageId } }; return; }
      assert.ok(query.source && this.mailbox);
      const folder = this.mailbox.path;
      readPaths.push(folder);
      const from = folder === "Sent" ? a.email : "sender@example.test";
      const to = folder === "Sent" ? recipient : a.email;
      yield { uid, flags: new Set(), source: oversized ? Buffer.alloc(rawMailLimit + 1) : Buffer.from(
        `From: ${from}\r\nTo: ${to}\r\nMessage-ID: ${messageId}\r\nSubject: ${folder} copy\r\n\r\n${folder} body`) };
    });
    const app = express();
    app.use(express.json());
    mountWorkspace(app);
    const server = app.listen(0, "127.0.0.1");
    const jobs = new HistoryImports(() => {});
    put("account", gmailImap.id, gmailImap);
    jobs.resume();
    try {
      await new Promise<void>(resolve => server.once("listening", resolve));
      const address = server.address();
      assert.ok(address && typeof address !== "string");
      const fetchSent = async () => {
        const response = await fetch(`http://127.0.0.1:${address.port}/api/accounts/${gmailImap.id}/sent/sync`, {
          method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ bound: 1 }),
        });
        assert.equal(response.status, 200);
        assert.equal((await response.json()).count, 1);
      };
      const importFolder = async (folder: HistoryFolder) => {
        jobs.act(gmailImap, folder, "start");
        return waitFor(jobs, folder, "complete", gmailImap);
      };
      const assertGenuineSent = async () => {
        const { messages } = await mailSummaryChanges();
        const sent = filterMail(messages, { view: "sent", tab: "primary", query: "", accountFilter: gmailImap.id,
          readFilter: "all", relevanceFilter: "all", sort: "newest" });
        assert.deepEqual(sent.map(mail => mail.id), [sentId]);
        assert.equal(sent[0].subject, "Sent copy");
        assert.deepEqual(replyRecipients(sent[0], [a.email]), { to: [recipient], cc: [] });
      };

      assert.equal((await importFolder("archive")).imported, 1);
      const archive = { ...get("mail", archiveId)!, pinned: true };
      put("mail", archiveId, archive);
      put("mail", inboxId, { ...archive, id: inboxId, remoteId: "11:8", mailbox: undefined, archived: false, subject: "Forged inbox copy" });
      const forged = get("mail", inboxId);
      assert.ok(forged);
      assert.equal((await importFolder("sent")).imported, 1);
      assert.deepEqual(get("mail", archiveId), archive);
      assert.deepEqual(get("mail", inboxId), forged);
      await assertGenuineSent();
      await fetchSent();
      await assertGenuineSent();

      remove("mail", inboxId);
      remove("mail", archiveId);
      readPaths.length = 0;
      assert.equal((await importFolder("archive")).imported, 0, "Sent first suppresses an All Mail duplicate");
      assert.equal(get("mail", archiveId), undefined);
      assert.deepEqual(readPaths, []);
      uid++;
      assert.equal((await importFolder("sent")).imported, 0, "another known Sent record can deduplicate by Message-ID");
      assert.deepEqual(readPaths, []);
      uid = sentUid;

      remove("mail", sentId);
      await fetchSent();
      assert.equal((await importFolder("sent")).imported, 0, "Fetch Sent first uses the same exact ID");
      assert.deepEqual(readPaths, ["Sent"], "history doesn't fetch the exact cached Sent body");
      await assertGenuineSent();

      remove("mail", sentId);
      oversized = true;
      const coverage = await importFolder("archive");
      assert.deepEqual(
        { examined: coverage.examined, imported: coverage.imported, skippedOversized: coverage.skippedOversized },
        { examined: 1, imported: 0, skippedOversized: 1 },
      );
      assert.equal(get("historyImport", `${gmailImap.id}:archive`)?.skippedOversized, 1);
    } finally {
      jobs.suspend();
      jobs.forget(gmailImap.id);
      for (const id of [sentId, inboxId, archiveId]) remove("mail", id);
      remove("coverage", gmailImap.id);
      remove("account", gmailImap.id);
      await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    }
  });

  first.act(a, "sent", "start");
  await held;
  const inboxList: typeof providers.imap.list = async (_account, _cached, saveBatch) => {
    saveBatch?.([mail("inbox", "inbox-message")]);
    return [];
  };
  t.mock.method(providers.imap, "list", inboxList);
  assert.deepEqual(await syncMail(), { errors: [] });
  assert.equal(get("mail", "a:inbox")?.archived, false, "Inbox refresh completes during a held provider request");
  cache("inbox", "inbox-message");
  first.act(a, "sent", "stop");
  release({ examined: 1, messages: [mail("late-sent")] });
  invalidPage = false;
  first.act(a, "archive", "resume");
  const completed = await waitFor(first, "archive", "complete");
  assert.deepEqual([completed.examined, completed.imported, resumed], [20, 2, 1]);
  assert.equal(completed.skippedOversized, 3);
  assert.equal(get("mail", "a:other-folder"), undefined);
  assert.equal(get("mail", "a:late-sent"), undefined);
  assert.ok(get("mail", "a:inbox")?.pinned);

  first.suspend();
  await quiesceMailWork(2000);
  put("historyImport", "a:archive", { ...get("historyImport", "a:archive")!, status: "running", cursor });
  const { stdout } = await promisify(execFile)(process.execPath, ["--import", "tsx", "--input-type=module", "-e", `
    import assert from "node:assert/strict";
    import { setTimeout } from "node:timers/promises";
    import { HistoryImports } from "./legacy/electron/server/history-import.ts";
    import { get, closeStore } from "./legacy/electron/server/store.ts";
    const a = get("account", "a");
    let calls = 0;
    const jobs = new HistoryImports(() => {}, async (_account, folder, saved) => {
      calls++;
      assert.equal(folder, "archive");
      assert.deepEqual(saved, ${JSON.stringify(cursor)});
      return { examined: 1, messages: [get("mail", "a:archive-2")] };
    });
    jobs.resume();
    for (let tries = 0; tries < 100 && jobs.status(a)[1].status === "running"; tries++) await setTimeout(10);
    const [sent, archive] = jobs.status(a);
    assert.deepEqual([calls, sent.status, archive.status, archive.examined, archive.imported], [1, "stopped", "complete", 21, 2]);
    assert.equal(archive.skippedOversized, 3);
    jobs.forget(a.id);
    assert.deepEqual(jobs.status(a).map(item => item.status), ["idle", "idle"]);
    jobs.suspend();
    closeStore();
    console.log("Encrypted history reopened and resumed");
  `], { timeout: 15000 });
  assert.match(stdout, /Encrypted history reopened and resumed/);
  assert.equal(get("historyImport", "a:archive"), undefined);
});
