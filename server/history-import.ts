import { createHash } from "node:crypto";
import type express from "express";
import { z } from "zod";
import { historyFolderLabel, historyFolders, historyImportUnsupported, type HistoryFolder, type HistoryImportAction, type HistoryImportProgress } from "../shared/history-import.js";
import { assertMailAvailable, mailIsQuiesced, runMailWork, trackMailWork } from "./mail-actions.js";
import { fetchHistoryPage, HistoryFolderUnavailable, SyncError, type HistoryCursor } from "./providers.js";
import { sortMail } from "./sorting.js";
import { all, get, hasRecord, put, remove, transaction, withMailIdentities, type StoredAccount } from "./store.js";

export type HistoryCheckpoint = HistoryImportProgress & {
  connection: string;
  cursor?: HistoryCursor;
};

const keyOf = (accountId: string, folder: HistoryFolder) => `${accountId}:${folder}`;
const connectionOf = (a: StoredAccount) => createHash("sha256")
  .update(JSON.stringify([a.provider, a.email, Object.entries(a.credentials).sort(([left], [right]) => left.localeCompare(right))]))
  .digest("hex");
function initial(a: StoredAccount, folder: HistoryFolder): HistoryImportProgress {
  const explanation = historyImportUnsupported(a.provider);
  return { accountId: a.id, folder, label: historyFolderLabel(folder, a.provider), status: explanation ? "unavailable" : "idle",
    examined: 0, imported: 0, ...(explanation ? { explanation } : {}) };
}
function publicProgress({ connection: _connection, cursor: _cursor, ...progress }: HistoryCheckpoint): HistoryImportProgress {
  return progress;
}

export class HistoryImports {
  private suspended = true;
  private active = new Map<string, AbortController>();
  private notification?: ReturnType<typeof setTimeout>;

  constructor(private changed: () => void, private fetchPage = fetchHistoryPage) {}

  private notify() {
    this.notification ??= setTimeout(() => {
      this.notification = undefined;
      this.changed();
    }, 120);
    this.notification.unref();
  }

  status(a: StoredAccount): HistoryImportProgress[] {
    return historyFolders.map(folder => {
      if (historyImportUnsupported(a.provider)) return initial(a, folder);
      const stored = get("historyImport", keyOf(a.id, folder));
      return stored?.connection === connectionOf(a) ? publicProgress(stored) : initial(a, folder);
    });
  }

  act(a: StoredAccount, folder: HistoryFolder, action: HistoryImportAction): HistoryImportProgress {
    assertMailAvailable();
    if (historyImportUnsupported(a.provider)) return initial(a, folder);
    const key = keyOf(a.id, folder);
    const connection = connectionOf(a);
    const stored = get("historyImport", key);
    const current = stored?.connection === connection ? stored : undefined;
    if (action === "stop") {
      if (!current || current.status !== "running") return current ? publicProgress(current) : initial(a, folder);
      const stopped = { ...current, status: "stopped" as const, updatedAt: Date.now() };
      put("historyImport", key, stopped);
      this.active.get(key)?.abort();
      this.notify();
      return publicProgress(stopped);
    }
    if (current?.status === "running") {
      this.schedule(key);
      return publicProgress(current);
    }
    if (action === "resume" && (!current || current.status === "complete" || current.status === "unavailable"))
      return current ? publicProgress(current) : initial(a, folder);
    const running: HistoryCheckpoint = {
      ...(action === "resume" && current ? current : initial(a, folder)),
      connection, status: "running", updatedAt: Date.now(), explanation: undefined,
    };
    put("historyImport", key, running);
    this.notify();
    this.schedule(key);
    return publicProgress(running);
  }

  suspend() {
    this.suspended = true;
    for (const controller of this.active.values()) controller.abort();
  }

  resume() {
    this.suspended = false;
    for (const stored of all("historyImport")) {
      const key = keyOf(stored.accountId, stored.folder);
      const a = get("account", stored.accountId);
      if (!a || historyImportUnsupported(a.provider) || stored.connection !== connectionOf(a)) remove("historyImport", key);
      else if (stored.status === "running") this.schedule(key);
    }
  }

  forget(accountId: string) {
    for (const folder of historyFolders) {
      const key = keyOf(accountId, folder);
      remove("historyImport", key);
      this.active.get(key)?.abort();
    }
  }

  private schedule(key: string) {
    if (this.suspended || mailIsQuiesced() || this.active.has(key)) return;
    const checkpoint = get("historyImport", key);
    if (checkpoint?.status !== "running") return;
    const a = get("account", checkpoint.accountId);
    if (!a || checkpoint.connection !== connectionOf(a)) {
      remove("historyImport", key);
      return;
    }
    const controller = new AbortController();
    this.active.set(key, controller);
    void trackMailWork(() => this.page(key, checkpoint, a, controller.signal))
      .catch(() => { this.suspend(); })
      .finally(() => {
        this.active.delete(key);
        if (!this.suspended) setImmediate(() => this.schedule(key));
      });
  }

  private async page(key: string, checkpoint: HistoryCheckpoint, a: StoredAccount, signal: AbortSignal) {
    const current = () => {
      signal.throwIfAborted();
      const saved = get("historyImport", key);
      const owner = get("account", a.id);
      return saved?.status === "running" && saved.connection === checkpoint.connection && owner && connectionOf(owner) === checkpoint.connection;
    };
    try {
      // The lookup closes over metadata, not bodies. It is rebuilt if the store
      // invalidates the snapshot while the provider is reading.
      const scope = checkpoint.folder === "sent" ? "sent" : "total";
      const known = await withMailIdentities(a.id, lookup => lookup, scope);
      const page = await this.fetchPage(a, checkpoint.folder, checkpoint.cursor, signal, known);
      signal.throwIfAborted();
      const committed = await runMailWork(() => withMailIdentities(a.id, lookup => transaction(() => {
        if (!current()) return false;
        let imported = 0;
        const seen = new Set<string>();
        const rules = all("rule");
        for (const mail of page.messages) {
          const messageId = a.provider !== "gmail" ? mail.messageId : undefined;
          if (hasRecord("mail", mail.id) || lookup(mail.id, messageId) || messageId && seen.has(messageId)) continue;
          if (messageId) seen.add(messageId);
          put("mail", mail.id, {
            ...mail, ...sortMail(mail, rules), archived: !mail.labelIds?.includes("INBOX"), snoozedUntil: null,
          });
          for (const [id, content] of page.attachments?.get(mail.id) ?? [])
            put("attachment", `${mail.id}:${id}`, { accountId: a.id, content });
          imported++;
        }
        const skippedOversized = (checkpoint.skippedOversized ?? 0) + (page.skippedOversized ?? 0);
        put("historyImport", key, {
          ...checkpoint, cursor: page.next, status: page.next ? "running" : "complete",
          examined: checkpoint.examined + page.examined, imported: checkpoint.imported + imported, updatedAt: Date.now(),
          ...(skippedOversized ? { skippedOversized } : {}),
        });
        return true;
      }), scope));
      if (committed) this.notify();
    } catch (error) {
      if (signal.aborted || mailIsQuiesced() || !current()) return;
      const unavailable = error instanceof HistoryFolderUnavailable;
      put("historyImport", key, {
        ...checkpoint, status: unavailable ? "unavailable" : "failed", updatedAt: Date.now(),
        explanation: unavailable || error instanceof SyncError ? error.message : "History import could not read the next page. Previously imported mail was kept.",
      });
      this.notify();
    }
  }
}

export function mountHistoryImport(app: express.Express, history: HistoryImports) {
  app.get("/api/accounts/:id/history-import", (req, res) => {
    const a = get("account", req.params.id);
    if (!a) return res.status(404).json({ error: "Account not found." });
    res.json({ folders: history.status(a) });
  });
  app.post("/api/accounts/:id/history-import/:folder/:action", (req, res) => {
    const a = get("account", req.params.id);
    if (!a) return res.status(404).json({ error: "Account not found." });
    const folder = z.enum(historyFolders).parse(req.params.folder);
    const action = z.enum(["start", "stop", "resume"]).parse(req.params.action);
    z.object({}).strict().parse(req.body ?? {});
    res.json({ progress: history.act(a, folder, action) });
  });
}
