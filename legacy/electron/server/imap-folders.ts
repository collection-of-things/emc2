import type express from "express";
import type { ImapFlow, ListResponse } from "imapflow";
import { simpleParser } from "mailparser";
import { z } from "zod";
import { imapFolderBrowseLimit, imapFolderLimit, type ImapFolder, type ImapFolderBrowse, type ImapFolderList, type ImapFolderRole, type Mail } from "../shared/types.js";
import { account, all, get, mailSummaryChanges, put, putBatch, remove, type StoredAccount } from "./store.js";
import { imap, imapFetch, imapOperation, parse, recoverImapMetadata, syncOperation, type Incoming } from "./providers.js";
import { findMail, runMailWork, trackMailWork } from "./mail-actions.js";
import { sameImapAccount } from "./imap-watch.js";
import { sortMail } from "./sorting.js";
import { imapSourceQuery, rawMailLimit } from "./mime-limits.js";

const roleFlags: Record<string, ImapFolderRole> = {
  "\\archive": "archive", "\\all": "all", "\\sent": "sent", "\\drafts": "drafts",
  "\\trash": "trash", "\\junk": "junk", "\\flagged": "flagged", "\\important": "important",
};
// These folders have their own views or actions, or hold copies of other mail.
const ownView: (ImapFolderRole | undefined)[] = ["inbox", "sent", "drafts", "trash", "junk"];
const notDestination: (ImapFolderRole | undefined)[] = ["archive", "sent", "drafts", "trash", "junk", "all", "flagged", "important"];
const isInbox = (path: string) => path.toUpperCase() === "INBOX";
const validUid = (uid: unknown): uid is number => Number.isSafeInteger(uid) && (uid as number) >= 1 && (uid as number) <= 4294967295;

export const folderPathSchema = z.string().min(1).max(1024).refine((path) => !/[\u0000-\u001f\u007f]/.test(path), "Invalid folder.");

// Roles come only from flags the server declares: ImapFlow's specialUse also
// guesses from localized names. A flag on several folders names none of them.
export function imapFolders(listed: ListResponse[]): ImapFolder[] {
  // A \NonExistent parent of listed folders stays as a container (RFC 5258).
  const gone = (folder: ListResponse) => [...folder.flags].some((flag) => flag.toLowerCase() === "\\nonexistent");
  const parents = new Set(listed.map((folder) => folder.parentPath));
  const existing = listed.filter((folder) => folder.path && (!gone(folder) || parents.has(folder.path)));
  const declared = (folder: ListResponse) => [...folder.flags].map((flag) => roleFlags[flag.toLowerCase()]).filter(Boolean);
  const counts = new Map<ImapFolderRole, number>();
  for (const folder of existing) for (const role of new Set(declared(folder))) counts.set(role, (counts.get(role) || 0) + 1);
  return existing.map((folder) => {
    const unique = declared(folder).filter((role) => counts.get(role) === 1);
    const role = isInbox(folder.path) ? "inbox" : unique.length === 1 ? unique[0] : undefined;
    const ambiguous = !isInbox(folder.path) && declared(folder).length > 0 && !role;
    const selectable = !gone(folder) && ![...folder.flags].some((flag) => flag.toLowerCase() === "\\noselect");
    return {
      path: folder.path,
      name: isInbox(folder.path) ? "Inbox" : folder.name || folder.path,
      ...(folder.parentPath ? { parent: folder.parentPath } : {}),
      ...(role ? { role } : {}),
      selectable,
      browsable: selectable && !ambiguous && !ownView.includes(role),
      destination: selectable && !ambiguous && !notDestination.includes(role),
    };
  });
}

async function withImap<T>(a: StoredAccount, work: (client: ImapFlow) => Promise<T>, signal?: AbortSignal, confirmed?: () => boolean): Promise<T> {
  signal?.throwIfAborted();
  const client = imap(a);
  const cancel = () => client.close();
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    await imapOperation(client, () => client.connect());
    return await work(client);
  } finally {
    signal?.removeEventListener("abort", cancel);
    try {
      if (client.usable && !signal?.aborted) await imapOperation(client, () => client.logout());
      else client.close();
    } catch (error) {
      // A confirmed move must not become retryable because cleanup failed.
      if (!confirmed?.()) throw error;
      try { client.close(); } catch {}
    }
  }
}

async function listed(client: ImapFlow) {
  const folders = imapFolders(await imapOperation(client, () => client.list()));
  return { folders: folders.slice(0, imapFolderLimit), complete: folders.length <= imapFolderLimit };
}

function imapAccount(id: string) {
  const a = account(id);
  if (a.provider === "gmail") throw new Error("Gmail accounts use labels instead of folders.");
  if (a.provider === "microsoft") throw new Error("Outlook / Microsoft 365 folders are not supported yet.");
  return a;
}

export async function listImapFolders(accountId: string, signal?: AbortSignal): Promise<ImapFolderList> {
  const a = imapAccount(accountId);
  const { folders, complete } = await withImap(a, listed, signal);
  return { accountId: a.id, folders, limit: imapFolderLimit, complete };
}

type Cached = Pick<Mail, "id" | "remoteId" | "messageId" | "mailbox" | "archived" | "direction">;
// An Inbox email another client filed away is archived by Inbox sync without
// a folder; finding it in a folder records where it went.
const unfiled = (mail: Cached) => mail.archived && !mail.mailbox && mail.direction !== "sent" && /^\d+:[1-9]\d*$/.test(mail.remoteId);
// EXAMINE, ENVELOPE and BODY.PEEK leave flags unchanged.
export async function fetchImapFolder(a: StoredAccount, path: string, cached: Cached[], signal?: AbortSignal) {
  return withImap(a, async (client) => {
    const { folders } = await listed(client);
    const folder = folders.find((candidate) => candidate.path === path);
    if (!folder) throw new Error("This folder is no longer available. Refresh the folder list.");
    if (!folder.browsable) throw new Error(folder.selectable ? "This folder has its own view." : "This folder only contains other folders.");
    const lock = await imapOperation(client, () => client.getMailboxLock(path, { readOnly: true }));
    try {
      if (!client.mailbox || client.mailbox.path !== path || !/^[1-9]\d*$/.test(String(client.mailbox.uidValidity)))
        throw new Error("This folder's identifiers are unavailable. Try again later.");
      const { exists } = client.mailbox;
      const validity = String(client.mailbox.uidValidity);
      const remoteId = (uid: number) => `mailbox:${Buffer.from(path).toString("base64url")}:${validity}:${uid}`;
      // Copies from an earlier UIDVALIDITY are replaced, not counted as cached.
      const current = cached.filter((mail) => mail.mailbox?.path !== path || mail.mailbox.uidValidity === validity);
      const ids = new Set(current.flatMap((mail) => [mail.id, `${a.id}:${mail.remoteId}`]));
      const bound = new Set(current.flatMap((mail) => mail.mailbox ? [`${mail.mailbox.path}\n${mail.mailbox.uidValidity}\n${mail.mailbox.uid}`] : []));
      const byMessageId = new Map(current.flatMap((mail) => mail.messageId ? [[mail.messageId, mail] as const] : []));
      const mailbox = (uid: number) => ({ path, uidValidity: validity, uid });
      const present: number[] = [];
      const wanted: number[] = [];
      const oversized = new Set<number>();
      const rebind: { id: string; uid: number; unread: boolean }[] = [];
      let elsewhere = 0;
      signal?.throwIfAborted();
      if (exists) for await (const item of imapFetch(client, `${Math.max(1, exists - imapFolderBrowseLimit + 1)}:*`, { uid: true, envelope: true, size: true, flags: true })) {
        if (!validUid(item.uid) || present.includes(item.uid) || present.length >= imapFolderBrowseLimit)
          throw new Error("This folder changed while it was read. Try again.");
        present.push(item.uid);
        const messageId = item.envelope?.messageId;
        if (ids.has(`${a.id}:${remoteId(item.uid)}`) || bound.has(`${path}\n${validity}\n${item.uid}`)) continue;
        const copy = messageId ? byMessageId.get(messageId) : undefined;
        if (copy && unfiled(copy)) {
          rebind.push({ id: copy.id, uid: item.uid, unread: !item.flags?.has("\\Seen") });
          byMessageId.set(messageId!, { ...copy, mailbox: mailbox(item.uid) });
        } else if (copy) elsewhere++;
        else wanted.push(item.uid);
        if (copy) continue;
        if (messageId) byMessageId.set(messageId, { id: "", remoteId: remoteId(item.uid), messageId, archived: true, mailbox: mailbox(item.uid) });
        if ((item.size || 0) > rawMailLimit) oversized.add(item.uid);
      }
      const messages: Incoming[] = [];
      // Oversized emails keep their headers and attachment list, as in Inbox sync.
      for (const uid of oversized) {
        signal?.throwIfAborted();
        const metadata = await imapOperation(client, () => client.fetchOne(String(uid), { uid: true, envelope: true, bodyStructure: true, flags: true }, { uid: true }));
        if (!metadata || metadata.uid !== uid) throw new Error("Email source or identity is unavailable.");
        messages.push({ ...await recoverImapMetadata(a, remoteId(uid), metadata), mailbox: mailbox(uid) });
      }
      const ordinary = wanted.filter((uid) => !oversized.has(uid));
      for (let offset = 0; offset < ordinary.length; offset += 10) {
        signal?.throwIfAborted();
        const chunk = ordinary.slice(offset, offset + 10);
        for await (const item of imapFetch(client, chunk.join(","), { uid: true, source: imapSourceQuery, flags: true }, { uid: true })) {
          if (!item.source || !item.flags || !chunk.includes(item.uid)) throw new Error("Email source or identity is unavailable.");
          const parsed = await syncOperation(a.provider, "parse", () => parse(a, remoteId(item.uid), item.source!, !item.flags!.has("\\Seen")));
          messages.push({ ...parsed, mailbox: mailbox(item.uid) });
        }
      }
      return { total: exists, validity, present, messages, rebind, elsewhere };
    } finally { lock.release(); }
  }, signal);
}

// Import a folder's newest emails. Cached copies bound to this folder that it
// no longer holds within the examined range are removed, so mail moved in the
// provider does not stay listed twice.
export async function browseImapFolder({ accountId, path, signal }: { accountId: string; path: string; signal?: AbortSignal }): Promise<ImapFolderBrowse> {
  const a = imapAccount(accountId);
  const cached = (await mailSummaryChanges(undefined, undefined, signal)).messages.filter((mail) => mail.accountId === a.id);
  const found = await fetchImapFolder(a, path, cached, signal);
  const complete = found.total <= imapFolderBrowseLimit;
  const oldest = Math.min(...found.present);
  const { imported, removed } = await runMailWork(async () => {
    signal?.throwIfAborted();
    if (!all("account").some((current) => sameImapAccount(current, a)))
      throw new Error("Account changed while the folder was read. Nothing was imported.");
    // Only bindings that existed before the folder was read can be stale; a move
    // made meanwhile bound its email to a UID this read could not see.
    const binding = (mail: Cached) => mail.mailbox && `${mail.id}\n${mail.mailbox.path}\n${mail.mailbox.uidValidity}\n${mail.mailbox.uid}`;
    const before = new Set(cached.map(binding));
    const stale = all("mail").filter((mail) => mail.accountId === a.id && mail.direction !== "sent" && mail.mailbox?.path === path && before.has(binding(mail)) &&
      (mail.mailbox.uidValidity !== found.validity || (!found.present.includes(mail.mailbox.uid) && (complete || mail.mailbox.uid >= oldest))));
    for (const mail of stale) remove("mail", mail.id);
    const rules = all("rule");
    const fresh: [string, Mail][] = found.messages.filter((mail) => !get("mail", mail.id)).map((mail) => [mail.id, {
      ...mail, ...sortMail(mail, rules), archived: true, snoozedUntil: null,
    }]);
    putBatch("mail", fresh);
    let filed = 0;
    for (const { id, uid, unread } of found.rebind) {
      const latest = get("mail", id);
      if (!latest || latest.accountId !== a.id || !unfiled(latest)) continue;
      put("mail", id, { ...latest, unread, mailbox: { path, uidValidity: found.validity, uid } });
      filed++;
    }
    return { imported: fresh.length + filed, removed: stale.length };
  });
  return { accountId: a.id, path, limit: imapFolderBrowseLimit, total: found.total, examined: found.present.length,
    imported, elsewhere: found.elsewhere, removed, complete };
}

// Move one Inbox or folder email to another folder of the same account. Only
// MOVE is used: a COPY + Deleted + EXPUNGE fallback can expunge unrelated mail.
// Returns the destination identity when the server reports it (UIDPLUS).
type MovedIdentity = { path: string; uidValidity: string; uid: number; inbox?: Incoming };
export async function moveImapMail(a: StoredAccount, m: Mail, destination: string): Promise<MovedIdentity | undefined> {
  if (m.direction === "sent" || m.remoteId.startsWith("sent:")) throw new Error("Sent email cannot be moved here. Move it in your provider.");
  const inbox = /^(\d+):([1-9]\d*)$/.exec(m.remoteId);
  const source = m.mailbox ? { path: m.mailbox.path, validity: m.mailbox.uidValidity, uid: m.mailbox.uid }
    : !m.archived && inbox ? { path: "INBOX", validity: inbox[1], uid: Number(inbox[2]) } : undefined;
  if (!source || !validUid(source.uid)) throw new Error("This email has no confirmed folder. Open its folder, then move it.");
  if (m.archived && !m.messageId) throw new Error("This email has no Message-ID. Move it in your provider.");
  let confirmed = false;
  return withImap(a, async (client): Promise<MovedIdentity | undefined> => {
    const rev2 = client.enabled.has("IMAP4REV2") || (client.capabilities.has("IMAP4rev2") && !client.capabilities.has("IMAP4rev1"));
    if (!client.capabilities.has("MOVE") && !rev2) throw new Error("This server does not support safe moves. Move this email in your provider.");
    const { folders } = await listed(client);
    const target = folders.find((folder) => folder.path === destination);
    if (!target) throw new Error("This folder is no longer available. Refresh the folder list.");
    if (!target.destination) throw new Error("Mail cannot be moved to this folder here.");
    if (target.path === source.path || (isInbox(target.path) && isInbox(source.path))) throw new Error("This email is already in that folder.");
    let identity: MovedIdentity | undefined;
    const lock = await imapOperation(client, () => client.getMailboxLock(source.path));
    try {
      const box = client.mailbox;
      if (!box || (isInbox(source.path) ? !isInbox(box.path) : box.path !== source.path) || String(box.uidValidity) !== source.validity)
        throw new Error("Folder identifiers changed. Sync before moving this email.");
      if (box.readOnly) throw new Error("This folder is read-only on the server.");
      if (m.messageId) {
        const candidate = await imapOperation(client, () => client.fetchOne(String(source.uid), { headers: ["message-id"] }, { uid: true }));
        if (!candidate || candidate.uid !== source.uid || !candidate.headers || (await simpleParser(candidate.headers)).messageId !== m.messageId)
          throw new Error("Email identity changed. It was not moved.");
      }
      const moved = await imapOperation(client, () => client.messageMove(String(source.uid), target.path, { uid: true }));
      if (!moved) throw new Error("The move was not confirmed. Check the folder in your provider before trying again.");
      confirmed = true;
      const uid = moved.uidMap?.get(source.uid);
      if (validUid(uid) && /^[1-9]\d*$/.test(String(moved.uidValidity))) identity = { path: target.path, uidValidity: String(moved.uidValidity), uid };
    } finally {
      try { lock.release(); }
      catch (error) { if (!confirmed) throw error; }
    }
    if (!identity || !isInbox(identity.path)) return identity;
    // Read the email under its Inbox identity so local state can move with it.
    try { return { ...identity, inbox: await readInboxMail(client, a, identity, m.messageId) }; }
    catch { return identity; }
  }, undefined, () => confirmed);
}

async function readInboxMail(client: ImapFlow, a: StoredAccount, identity: MovedIdentity, messageId?: string) {
  const lock = await imapOperation(client, () => client.getMailboxLock("INBOX", { readOnly: true }));
  try {
    if (String(client.mailbox && client.mailbox.uidValidity) !== identity.uidValidity) return undefined;
    const uid = String(identity.uid);
    const remoteId = `${identity.uidValidity}:${identity.uid}`;
    // Oversized emails keep their headers and attachment list, as in Inbox sync.
    const head = await imapOperation(client, () => client.fetchOne(uid, { uid: true, size: true, envelope: true, bodyStructure: true, flags: true }, { uid: true }));
    if (!head || head.uid !== identity.uid || !head.flags) return undefined;
    let inbox: Incoming;
    if ((head.size || 0) > rawMailLimit) inbox = await recoverImapMetadata(a, remoteId, head);
    else {
      const item = await imapOperation(client, () => client.fetchOne(uid, { uid: true, source: imapSourceQuery, flags: true }, { uid: true }));
      if (!item || item.uid !== identity.uid || !item.source || !item.flags) return undefined;
      inbox = await syncOperation(a.provider, "parse", () => parse(a, remoteId, item.source!, !item.flags!.has("\\Seen")));
    }
    return !messageId || inbox.messageId === messageId ? inbox : undefined;
  } finally { lock.release(); }
}

// A confirmed move rebinds the cached email to its destination folder. Inbox
// keys mail and attachment IDs by the Inbox UID, so a move there stores the
// email read under that identity with its local state. Without the new
// identifiers the cached copy is removed and the next browse or sync imports it.
export function moveMessage(id: string, destination: string, beforeExecution?: () => void) {
  return runMailWork(async () => {
    beforeExecution?.();
    const m = findMail(id);
    const a = imapAccount(m.accountId);
    const identity = await moveImapMail(a, m, destination);
    const latest = get("mail", id);
    if (!latest) return { moved: true, mail: undefined };
    if (identity?.inbox) {
      const { inbox } = identity;
      const saved: Mail = {
        ...(get("mail", inbox.id) ?? inbox), category: latest.category, relevance: latest.relevance, reason: latest.reason,
        archived: false, snoozedUntil: latest.snoozedUntil || null,
        ...(latest.pinned ? { pinned: true } : {}), ...(latest.handled ? { handled: latest.handled } : {}),
      };
      remove("mail", id);
      put("mail", inbox.id, saved);
      return { moved: true, mail: saved };
    }
    if (!identity || isInbox(identity.path)) { remove("mail", id); return { moved: true, mail: undefined }; }
    const updated: Mail = { ...latest, mailbox: identity, archived: true, labelIds: latest.labelIds?.filter((label) => label !== "INBOX") };
    put("mail", id, updated);
    return { moved: true, mail: updated };
  });
}

export function mountImapFolders(app: express.Express, onChanged: () => void, assertIdle: () => void) {
  // Inherits the /api session, origin, CSRF, update and sync guards.
  const cancellable = <T>(req: express.Request, res: express.Response, next: express.NextFunction, work: (signal: AbortSignal) => Promise<T>, changed: (result: T) => boolean) => {
    const controller = new AbortController();
    const cancel = () => controller.abort();
    res.once("close", cancel);
    void trackMailWork(() => work(controller.signal))
      .then((result) => {
        if (changed(result)) onChanged();
        if (!res.destroyed) res.json(result);
      }, (error) => { if (!controller.signal.aborted) next(error); })
      .finally(() => res.off("close", cancel));
  };
  app.get("/api/accounts/:id/folders", (req, res, next) =>
    cancellable(req, res, next, (signal) => listImapFolders(req.params.id, signal), () => false));
  app.post("/api/accounts/:id/folders/browse", (req, res, next) => {
    const { path } = z.object({ path: folderPathSchema }).strict().parse(req.body);
    cancellable(req, res, next, (signal) => browseImapFolder({ accountId: req.params.id, path, signal }), (result) => !!(result.imported || result.removed));
  });
  app.post("/api/messages/:id/move", (req, res, next) => {
    const id = z.string().min(1).max(500).parse(req.params.id);
    const { path } = z.object({ path: folderPathSchema }).strict().parse(req.body);
    assertIdle();
    moveMessage(id, path, assertIdle).then((result) => { onChanged(); res.json(result); }, next);
  });
}
