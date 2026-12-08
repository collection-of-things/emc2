import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { ImapFlow, type ListResponse } from "imapflow";
import type { Mail } from "../shared/types.js";

// One private disposable profile per process, never the installed application's accounts.
const directory = mkdtempSync(path.join(tmpdir(), "emc2-imap-folders-"));
process.env.MAIL_DATA_DIR = directory;
process.env.MAIL_DATA_KEY = Buffer.alloc(32, 61).toString("base64");
const { all, get, put, remove } = await import("./store.js");
const { browseImapFolder, imapFolders, listImapFolders, moveMessage } = await import("./imap-folders.js");

type Box = { flags: string[]; validity: number; uidNext: number; readOnly?: boolean; messages: { uid: number; messageId: string; seen: boolean; size?: number }[] };
type Server = { boxes: Record<string, Box>; capabilities: string[]; moves: [string, string][]; failMove?: boolean; failLogout?: boolean; locks: [string, unknown][]; onLock?: () => void };

const account = { id: "i", email: "me@example.test", provider: "imap" as const, credentials: { imapHost: "imap.example.test", password: "synthetic-password" } };
const box = (validity: number, ids: string[], flags: string[] = []): Box => ({ flags, validity, uidNext: ids.length + 1, messages: ids.map((messageId, index) => ({ uid: index + 1, messageId: `<${messageId}@example.test>`, seen: true })) });
const source = (messageId: string) => Buffer.from(`From: Sender <sender@example.test>\r\nTo: me@example.test\r\nSubject: Synthetic ${messageId}\r\nMessage-ID: ${messageId}\r\n\r\nSynthetic body`);

// A synthetic IMAP server: LIST, EXAMINE/SELECT, FETCH and MOVE over in-memory folders.
function serve(t: TestContext, server: Server) {
  t.mock.method(ImapFlow.prototype, "connect", async function (this: ImapFlow) {
    this.usable = true;
    this.capabilities = new Map(server.capabilities.map((name) => [name, true]));
  });
  t.mock.method(ImapFlow.prototype, "logout", async () => { if (server.failLogout) throw new Error("synthetic logout failure"); });
  t.mock.method(ImapFlow.prototype, "close", () => {});
  t.mock.method(ImapFlow.prototype, "list", async () => Object.entries(server.boxes).map(([path, value]) => {
    const parts = path.split("/");
    return { path, name: parts.at(-1)!, parentPath: parts.slice(0, -1).join("/"), delimiter: "/", flags: new Set(value.flags), specialUse: path === "Gesendet" ? "\\Sent" : undefined } as unknown as ListResponse;
  }));
  t.mock.method(ImapFlow.prototype, "getMailboxLock", async function (this: ImapFlow, path: string, options: { readOnly?: boolean } = {}) {
    server.locks.push([path, options]);
    server.onLock?.();
    const value = server.boxes[path];
    this.mailbox = { path, delimiter: "/", flags: new Set(), uidValidity: BigInt(value.validity), uidNext: value.uidNext, exists: value.messages.length, readOnly: !!options.readOnly || !!value.readOnly };
    return { path, release() {} };
  });
  const current = (client: ImapFlow) => server.boxes[client.mailbox ? client.mailbox.path : ""];
  t.mock.method(ImapFlow.prototype, "fetch", async function* (this: ImapFlow, range: string, query: { envelope?: boolean }, options?: { uid?: boolean }) {
    const messages = current(this).messages;
    const chosen = options?.uid ? range.split(",").map((uid) => messages.find((m) => m.uid === Number(uid))!).filter(Boolean)
      : messages.slice(Number(range.split(":")[0]) - 1);
    for (const m of chosen) yield query.envelope ? { seq: 0, uid: m.uid, size: m.size ?? 200, envelope: { messageId: m.messageId }, flags: new Set(m.seen ? ["\\Seen"] : []) }
      : { seq: 0, uid: m.uid, flags: new Set(m.seen ? ["\\Seen"] : []), source: source(m.messageId) };
  });
  t.mock.method(ImapFlow.prototype, "fetchOne", async function (this: ImapFlow, uid: string, query: { source?: unknown }) {
    const m = current(this).messages.find((item) => item.uid === Number(uid));
    return m && { seq: 0, uid: m.uid, size: m.size ?? 200, ...(query.source ? { source: source(m.messageId) } : {}), headers: Buffer.from(`Message-ID: ${m.messageId}\r\n\r\n`), flags: new Set(["\\Seen"]),
      envelope: { messageId: m.messageId, subject: "Large synthetic", from: [{ name: "Sender", address: "sender@example.test" }], to: [{ address: "me@example.test" }] },
      bodyStructure: { type: "multipart/mixed", childNodes: [{ part: "2", type: "application/octet-stream", size: 12_000_000, encoding: "base64", dispositionParameters: { filename: "big.bin" } }] } };
  });
  t.mock.method(ImapFlow.prototype, "messageMove", async function (this: ImapFlow, uid: string, destination: string) {
    if (server.failMove) return false;
    const from = current(this);
    const index = from.messages.findIndex((m) => m.uid === Number(uid));
    const target = server.boxes[destination];
    const [moved] = from.messages.splice(index, 1);
    const next = target.uidNext++;
    target.messages.push({ ...moved, uid: next });
    server.moves.push([this.mailbox ? this.mailbox.path : "", destination]);
    return { path: this.mailbox ? this.mailbox.path : "", destination, uidValidity: BigInt(target.validity),
      ...(server.capabilities.includes("UIDPLUS") ? { uidMap: new Map([[Number(uid), next]]) } : {}) };
  });
}

function reset(boxes: Record<string, Box>, capabilities = ["MOVE", "UIDPLUS"]): Server {
  for (const mail of all("mail")) remove("mail", mail.id);
  put("account", account.id, account);
  return { boxes, capabilities, moves: [], locks: [] };
}
const inboxMail = (uid: number, messageId: string): Mail => ({ id: `i:1:${uid}`, accountId: "i", remoteId: `1:${uid}`, sender: "Sender", address: "sender@example.test", to: "me@example.test", subject: "Synthetic", body: "", preview: "", date: 1, unread: false, archived: false, snoozedUntil: null, category: "other", relevance: 1, reason: "", messageId: `<${messageId}@example.test>` });
const folderCopies = (path: string) => all("mail").filter((mail) => mail.mailbox?.path === path).map((mail) => mail.messageId).sort();
const controller = () => new AbortController().signal;

test("folder roles come only from declared flags and paths stay the identity", () => {
  const listed = (path: string, flags: string[], specialUse?: string) => ({ path, name: path.split("/").at(-1)!, parentPath: path.split("/").slice(0, -1).join("/"), delimiter: "/", flags: new Set(flags), specialUse }) as unknown as ListResponse;
  const folders = imapFolders([
    listed("INBOX", []), listed("Gesendet", [], "\\Sent"), listed("Entwürfe", ["\\Drafts"]), listed("Papierkorb", ["\\Trash"]),
    listed("Kunden", ["\\Noselect", "\\HasChildren"]), listed("Kunden/Projekte", []), listed("Privat/Projekte", []),
    listed("Alt", ["\\Archive"]), listed("Alt 2", ["\\Archive"]), listed("Gone", ["\\NonExistent"]),
    listed("Clients", ["\\NonExistent", "\\HasChildren"]), listed("Clients/Projekte", []),
  ]);
  assert.equal(folders[0].name, "Inbox", "Inbox shows its view name, not the protocol path");
  assert.deepEqual(folders.map(({ path, role, selectable, browsable, destination, parent }) => [path, role, parent, selectable, browsable, destination]), [
    ["INBOX", "inbox", undefined, true, false, true],
    // ImapFlow guesses Sent from the localized name; the server declared nothing.
    ["Gesendet", undefined, undefined, true, true, true],
    ["Entwürfe", "drafts", undefined, true, false, false],
    ["Papierkorb", "trash", undefined, true, false, false],
    ["Kunden", undefined, undefined, false, false, false],
    ["Kunden/Projekte", undefined, "Kunden", true, true, true],
    ["Privat/Projekte", undefined, "Privat", true, true, true],
    // Two folders claiming Archive name neither, and neither is offered.
    ["Alt", undefined, undefined, true, false, false],
    ["Alt 2", undefined, undefined, true, false, false],
    // A \NonExistent parent is kept as a container for its children.
    ["Clients", undefined, undefined, false, false, false],
    ["Clients/Projekte", undefined, "Clients", true, true, true],
  ]);
});

test("folder listing is bounded and says when it is incomplete", async (t) => {
  const boxes: Record<string, Box> = { INBOX: box(1, []) };
  for (let index = 0; index < 501; index++) boxes[`Folder ${index}`] = box(1, []);
  serve(t, reset(boxes));
  const list = await listImapFolders("i");
  assert.equal(list.folders.length, 500);
  assert.equal(list.complete, false);
  assert.equal(list.limit, 500);
});

test("browsing imports the newest mail read-only, skips copies cached elsewhere and resyncs removals", async (t) => {
  const server = reset({ INBOX: box(1, ["inbox-1"]), Projects: box(7, ["p1", "p2", "inbox-1"]), Kunden: box(1, [], ["\\Noselect"]), Trash: box(1, [], ["\\Trash"]) });
  serve(t, server);
  put("mail", "i:1:1", inboxMail(1, "inbox-1"));
  const first = await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() });
  assert.deepEqual(first, { accountId: "i", path: "Projects", limit: 50, total: 3, examined: 3, imported: 2, elsewhere: 1, removed: 0, complete: true });
  assert.deepEqual(server.locks, [["Projects", { readOnly: true }]]);
  assert.deepEqual(folderCopies("Projects"), ["<p1@example.test>", "<p2@example.test>"]);
  const imported = get("mail", `i:mailbox:${Buffer.from("Projects").toString("base64url")}:7:1`)!;
  assert.deepEqual([imported.archived, imported.mailbox], [true, { path: "Projects", uidValidity: "7", uid: 1 }]);

  const again = await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() });
  assert.deepEqual([again.imported, again.removed], [0, 0], "browsing twice keeps one copy");

  // Another client moved p1 away; the cached copy no longer matches the folder.
  server.boxes.Projects.messages.shift();
  assert.equal((await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() })).removed, 1);
  assert.deepEqual(folderCopies("Projects"), ["<p2@example.test>"]);

  // A new UIDVALIDITY invalidates every cached identity in the folder.
  server.boxes.Projects.validity = 8;
  const renumbered = await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() });
  assert.deepEqual([renumbered.removed, renumbered.imported], [1, 1]);
  assert.deepEqual(folderCopies("Projects"), ["<p2@example.test>"]);

  await assert.rejects(browseImapFolder({ accountId: "i", path: "Kunden", signal: controller() }), /only contains other folders/);
  await assert.rejects(browseImapFolder({ accountId: "i", path: "Trash", signal: controller() }), /has its own view/);
  await assert.rejects(browseImapFolder({ accountId: "i", path: "Missing", signal: controller() }), /no longer available/);
});

test("browsing a large folder imports only the newest 50 and reports it", async (t) => {
  serve(t, reset({ INBOX: box(1, []), Big: box(3, Array.from({ length: 60 }, (_, index) => `big-${index + 1}`)) }));
  const result = await browseImapFolder({ accountId: "i", path: "Big", signal: controller() });
  assert.deepEqual([result.total, result.examined, result.imported, result.complete], [60, 50, 50, false]);
  assert.ok(!folderCopies("Big").includes("<big-10@example.test>"));
  assert.ok(folderCopies("Big").includes("<big-60@example.test>"));
});

test("a confirmed move rebinds the cached email and a later browse keeps one copy", async (t) => {
  const server = reset({ INBOX: box(1, ["m1"]), "Kunden/Projekte": box(5, ["old"]), "Privat/Projekte": box(6, []) });
  serve(t, server);
  put("mail", "i:1:1", inboxMail(1, "m1"));
  const moved = await moveMessage("i:1:1", "Kunden/Projekte");
  assert.deepEqual(server.moves, [["INBOX", "Kunden/Projekte"]]);
  assert.deepEqual([moved.mail?.archived, moved.mail?.mailbox], [true, { path: "Kunden/Projekte", uidValidity: "5", uid: 2 }]);
  const browse = await browseImapFolder({ accountId: "i", path: "Kunden/Projekte", signal: controller() });
  assert.deepEqual([browse.imported, browse.removed], [1, 0]);
  assert.deepEqual(folderCopies("Kunden/Projekte"), ["<m1@example.test>", "<old@example.test>"]);
  assert.deepEqual(folderCopies("Privat/Projekte"), [], "the folder with the same name is a different destination");

  // Moving back stores the email under its Inbox UID with its local state.
  const handled: NonNullable<Mail["handled"]> = { at: 5, by: "you" };
  put("mail", "i:1:1", { ...get("mail", "i:1:1")!, pinned: true, snoozedUntil: 9_000_000_000_000, handled, category: "important" });
  const back = await moveMessage("i:1:1", "INBOX");
  assert.deepEqual(server.moves.at(-1), ["Kunden/Projekte", "INBOX"]);
  assert.equal(get("mail", "i:1:1"), undefined);
  assert.equal(back.mail?.id, "i:1:2");
  assert.deepEqual(get("mail", "i:1:2") && (({ remoteId, mailbox, archived, pinned, snoozedUntil, handled, category }) =>
    ({ remoteId, mailbox, archived, pinned, snoozedUntil, handled, category }))(get("mail", "i:1:2")!),
  { remoteId: "1:2", mailbox: undefined, archived: false, pinned: true, snoozedUntil: 9_000_000_000_000, handled, category: "important" });
});

test("failed, unsafe and uncertain moves report the outcome and keep the cached email", async (t) => {
  const server = reset({ INBOX: box(1, ["m1"]), Projects: box(5, []), Kunden: box(1, [], ["\\Noselect"]), Trash: box(1, [], ["\\Trash"]), Shared: box(2, ["s1"]) });
  serve(t, server);
  const original = inboxMail(1, "m1");
  put("mail", original.id, original);
  server.failMove = true;
  await assert.rejects(moveMessage(original.id, "Projects"), /not confirmed\. Check the folder in your provider before trying again/);
  assert.deepEqual(get("mail", original.id), original);
  // The retry after the provider recovers moves exactly once.
  server.failMove = false;
  await moveMessage(original.id, "Projects");
  assert.deepEqual(server.moves, [["INBOX", "Projects"]]);
  assert.equal(get("mail", original.id)!.mailbox?.path, "Projects");

  put("mail", original.id, original);
  server.boxes.INBOX.messages = [{ uid: 1, messageId: "<other@example.test>", seen: true }];
  await assert.rejects(moveMessage(original.id, "Projects"), /identity changed\. It was not moved/);
  server.boxes.INBOX.messages = [{ uid: 1, messageId: "<m1@example.test>", seen: true }];
  await assert.rejects(moveMessage(original.id, "Kunden"), /cannot be moved to this folder/);
  await assert.rejects(moveMessage(original.id, "Trash"), /cannot be moved to this folder/);
  await assert.rejects(moveMessage(original.id, "Elsewhere"), /no longer available/);
  await assert.rejects(moveMessage(original.id, "INBOX"), /already in that folder/);
  server.boxes.INBOX.validity = 2;
  await assert.rejects(moveMessage(original.id, "Projects"), /identifiers changed/);
  server.boxes.INBOX.validity = 1;
  server.boxes.INBOX.readOnly = true;
  await assert.rejects(moveMessage(original.id, "Projects"), /read-only/);
  server.boxes.INBOX.readOnly = false;
  server.capabilities = ["UIDPLUS"];
  await assert.rejects(moveMessage(original.id, "Projects"), /does not support safe moves/);
  assert.equal(server.moves.length, 1, "no rejected move reached the server");
  assert.deepEqual(get("mail", original.id), original);
});

test("a move confirmed without new identifiers drops the stale copy and the destination imports it once", async (t) => {
  const server = reset({ INBOX: box(1, ["m1"]), Projects: box(5, []) }, ["MOVE"]);
  serve(t, server);
  put("mail", "i:1:1", inboxMail(1, "m1"));
  // Cleanup failing after a confirmed move must not turn it into a retryable error.
  server.failLogout = true;
  assert.deepEqual(await moveMessage("i:1:1", "Projects"), { moved: true, mail: undefined });
  server.failLogout = false;
  assert.equal(get("mail", "i:1:1"), undefined);
  const browse = await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() });
  assert.equal(browse.imported, 1);
  assert.deepEqual(folderCopies("Projects"), ["<m1@example.test>"]);
});

test("Gmail API accounts have labels, not folders", async () => {
  put("account", "g", { id: "g", email: "me@example.test", provider: "gmail", credentials: { refreshToken: "synthetic-token" } });
  await assert.rejects(listImapFolders("g"), /use labels/);
});

test("Outlook / Microsoft 365 accounts are rejected by IMAP folder operations without connecting to IMAP", async (t) => {
  let connected = false;
  t.mock.method(ImapFlow.prototype, "connect", async () => { connected = true; });
  put("account", "m", {
    id: "m",
    email: "me@contoso.test",
    provider: "microsoft",
    credentials: { refreshToken: "synthetic-ms-token", tenantId: "common" },
  });
  await assert.rejects(listImapFolders("m"), /Outlook \/ Microsoft 365|not supported/i);
  assert.equal(connected, false);
});

test("browsing records where another client filed an Inbox email instead of skipping it", async (t) => {
  const server = reset({ INBOX: box(1, []), Projects: box(5, ["m1", "m1"]) });
  serve(t, server);
  // Inbox sync archived the email without knowing its new folder.
  put("mail", "i:1:1", { ...inboxMail(1, "m1"), archived: true, pinned: true, unread: true });
  const result = await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() });
  assert.deepEqual([result.imported, result.elsewhere], [1, 1]);
  // The other client read it while filing it; the server flags win.
  assert.deepEqual([get("mail", "i:1:1")!.mailbox, get("mail", "i:1:1")!.pinned, get("mail", "i:1:1")!.unread], [{ path: "Projects", uidValidity: "5", uid: 1 }, true, false]);
  assert.deepEqual(folderCopies("Projects"), ["<m1@example.test>"]);
});

test("an oversized email is imported from its metadata without blocking the folder", async (t) => {
  const server = reset({ INBOX: box(1, []), Projects: box(5, ["small", "large"]) });
  server.boxes.Projects.messages[1].size = 9 * 1024 * 1024;
  serve(t, server);
  const result = await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() });
  assert.deepEqual([result.imported, result.complete], [2, true]);
  const large = all("mail").find((mail) => mail.messageId === "<large@example.test>")!;
  assert.deepEqual([large.mailbox, large.attachments?.map((file) => file.filename)], [{ path: "Projects", uidValidity: "5", uid: 2 }, ["big.bin"]]);

  // Moving it to Inbox keeps its pin through the same metadata path.
  put("mail", large.id, { ...large, pinned: true });
  const back = await moveMessage(large.id, "INBOX");
  assert.deepEqual([back.mail?.id, back.mail?.pinned, back.mail?.archived, back.mail?.attachments?.map((file) => file.filename)], ["i:1:1", true, false, ["big.bin"]]);
});

test("a move made while a folder is read is not removed as stale", async (t) => {
  const server = reset({ INBOX: box(1, []), Projects: box(5, ["p1"]) });
  serve(t, server);
  // Another confirmed move binds a pinned email to a UID this read cannot see.
  server.onLock = () => put("mail", "i:1:7", { ...inboxMail(7, "moved"), archived: true, pinned: true, mailbox: { path: "Projects", uidValidity: "5", uid: 9 } });
  const result = await browseImapFolder({ accountId: "i", path: "Projects", signal: controller() });
  assert.deepEqual([result.imported, result.removed], [1, 0]);
  assert.equal(get("mail", "i:1:7")?.pinned, true);
});
