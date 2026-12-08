import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";

const [, , mode, profile] = process.argv;
assert.ok(path.isAbsolute(profile));
assert.match(process.env.MAIL_DATA_KEY, /^[A-Za-z0-9+/]{43}=$/);
assert.match(process.env.MAIL_DESKTOP_TOKEN, /^[a-f0-9]{64}$/);
process.env.MAIL_DATA_DIR = profile;
process.env.MAIL_CONFIG_PATH = path.join(profile, "absent.env");
process.env.MAIL_STATIC_DIR = path.join(profile, "absent-assets");

async function run() {
if (mode === "seed" || mode === "change") {
  const variant = process.argv[4];
  if (mode === "change") assert.equal(readFileSync(path.join(profile, "synthetic"), "utf8"), "emc2 Node fixture\n");
  else
  mkdirSync(profile, { mode: 0o700 });
  const { appendUpload, beginUpload, closeStore, finishUpload, get, put, remove, transaction } = await import("../../legacy/electron/server/store.ts");
  const mail = (id, subject, changes = {}) => ({
    id, accountId: "imap", remoteId: id, sender: "Synthetic", address: "sender@example.test",
    to: "reader@example.test", subject, preview: "Preview", body: "Synthetic body not in summary",
    date: 1700000000000, unread: true, pinned: false, labelIds: [], category: "other",
    relevance: 1, reason: "", archived: false, snoozedUntil: null, ...changes,
  });
  if (mode === "change") {
    transaction(() => {
      remove("mail", "a-valid");
      put("mail", "z-added", mail("z-added", "Invoice"));
    });
    closeStore();
    return;
  }
  if (variant === "state") {
    const count = Number(process.argv[5] || 0);
    if (count > 0) {
      for (let offset = 0; offset < count; offset += 250) transaction(() => {
        for (let index = offset; index < Math.min(offset + 250, count); index++) {
          const id = `mail-${String(index).padStart(5, "0")}`;
          put("mail", id, mail(id, index % 2 ? "Weekly digest" : "Invoice", { body: "Synthetic message. ".repeat(128) }));
        }
      });
    } else {
      transaction(() => {
        put("rule", "Z", { id: "Z", sender: "unrelated@example.test", category: "important" });
        put("rule", "a", { id: "a", sender: "sender@example.test", condition: { field: "body", contains: "classify" }, tab: "social" });
        put("mail", "a-valid", mail("a-valid", "Newsletter"));
        put("mail", "b-missing", mail("b-missing", "Newsletter", { body: "Classify", attachments: [{ id: "one", filename: "synthetic.txt", size: 12, contentType: "text/plain", hidden: "Not projected" }] }));
        put("mail", "c-stale", mail("c-stale", "Password reset", { handled: { reason: "synthetic" } }));
        put("mail", "d-code", mail("d-code", "code 1245, invoice"));
        for (const [side, distance, subject] of [
          ["before", 20, "1245" + " ".repeat(19) + "code sale"],
          ["before", 21, "1245" + " ".repeat(20) + "code sale"],
          ["after", 20, "sale code" + " ".repeat(20) + "1245"],
          ["after", 21, "sale code" + " ".repeat(21) + "1245"],
        ]) {
          const id = `z-code-${side}-${distance}`;
          put("mail", id, mail(id, subject));
          remove("mailSummary", id);
        }
        const cached = get("mailSummary", "a-valid");
        put("mailSummary", "a-valid", { ...cached, summary: { ...cached.summary, preview: "Cached synthetic preview" } });
        remove("mailSummary", "b-missing");
        remove("mailSummary", "d-code");
        put("mailSummary", "c-stale", { version: 1, sourceDigest: "wrong", rulesDigest: "wrong", summary: { id: "c-stale", inboxTab: "promotions" } });
      });
    }
  } else if (variant === "draft-reads" || variant === "draft-mutations" || variant === "search") {
    put("account", "first", { id: "first", email: "first@example.test", ...(variant === "search" ? { name: "Café" } : {}), provider: "imap", credentials: {} });
    put("account", "second", { id: "second", email: "second@example.test", provider: "imap", credentials: {} });
    for (const [suffix, accountId, updatedAt] of [[1, "first", 10], [2, "first", 20], [3, "first", 20], [4, "second", 40]]) {
      const id = `01000000-0000-4000-8000-00000000000${suffix}`;
      put("draft", id, {
        id, accountId, revision: 1, updatedAt, to: "reader@example.test", cc: [], subject: "Synthetic draft",
        body: variant === "search" ? "Synthetic draft body" : " \uFEFF" + "x".repeat(198) + "\n\t😀 private end",
        sendUnknown: suffix === 2, bcc: ["bcc@example.test"], attachments: [{ filename: "synthetic.txt", contentType: "text/plain", content: "c3ludGhldGlj" }],
      });
    }
    if (variant === "search") {
      put("mail", "alpha", mail("alpha", "Café receipt", { accountId: "first", body: "Blue grape", pinned: true }));
      put("mail", "beta", mail("beta", "Thai เก่ง", { accountId: "second", body: "Blue pear", unread: false }));
      put("mail", "disconnected", mail("disconnected", "Café receipt"));
    }
    if (variant === "draft-mutations") {
      put("outbox", "02000000-0000-4000-8000-000000000001", {
        id: "02000000-0000-4000-8000-000000000001", state: "unknown",
        sourceDraftId: "01000000-0000-4000-8000-000000000003", sourceRevision: 1,
        accountId: "first", createdAt: 1, updatedAt: 1, dueAt: 1, review: true,
      });
    }
  } else if (["backup-source", "backup-node", "backup-rust"].includes(variant)) {
    const accountId = variant;
    put("account", accountId, { id: accountId, email: "backup@example.test", provider: "imap", credentials: {} });
    if (variant === "backup-source") {
      const bytes = Buffer.alloc(70000, 42);
      const upload = beginUpload(accountId, "synthetic.txt", "text/plain", bytes.length);
      appendUpload(upload, 0, bytes.subarray(0, 65536));
      appendUpload(upload, 1, bytes.subarray(65536));
      finishUpload(upload, bytes.length);
      const id = "05000000-0000-4000-8000-000000000001";
      put("draft", id, { id, accountId, revision: 1, updatedAt: 1, sendUnknown: true, to: ["backup@example.test"], subject: "Synthetic draft", body: "Private draft body",
        attachments: [{ id: upload, filename: "synthetic.txt", contentType: "text/plain", size: bytes.length }] });
      const mailId = accountId + ":mail";
      put("mail", mailId, mail(mailId, "Source", { accountId, pinned: true }));
      put("compose", "preferences", { templates: [], signatures: { [accountId]: "Synthetic signature" } });
      put("proposal", "backup-proposal", { id: "backup-proposal", accountId, agentId: "synthetic", action: "read",
        payload: { mailId }, digest: "synthetic", createdAt: 1, status: "pending" });
    }
  } else if (variant === "workspace") {
    put("account", "imap", { id: "imap", email: "reader@example.test", provider: "imap", credentials: {} });
    const { fingerprint } = await import("../../legacy/electron/server/workspace.ts");
    put("mail", "source", mail("source", "Source", { messageId: "root", threadId: "thread" }));
    put("mail", "reply", mail("reply", "Reply", { inReplyTo: "root", references: ["absent"], date: 1700000000001 }));
    put("mail", "other-account", mail("other-account", "Cross-account", { accountId: "other", threadId: "thread" }));
    put("mail", "different-token-space", mail("different-token-space", "Reference only", { messageId: "thread" }));
    put("commitment", "available", { id: "available", sourceMailId: "source" });
    put("commitment", "removed", { id: "removed", sourceMailId: "absent" });
    put("coverage", "imap", { accountId: "imap", truncated: true, bound: 25 });
    put("agentProvider", "legacy", { id: "legacy" });
    put("proposal", "fresh", { id: "fresh", agentId: "legacy", action: "draft", createdAt: 1, sourceMailId: "source", sourceFingerprint: fingerprint("source") });
    put("proposal", "stale", { id: "stale", action: "read", sourceMailId: "reply", sourceFingerprint: "old" });
    put("proposal", "unavailable", { id: "unavailable", action: "archive", sourceMailId: "absent" });
  } else if (variant === "mcp" || variant === "mcp-list-only") {
    put("account", "imap", { id: "imap", name: "Reader Example", email: "reader@example.test", provider: "imap", credentials: {} });
    put("account", "other", { id: "other", email: "other@example.test", provider: "imap", credentials: {} });
    put("mail", "source", mail("source", "Synthetic vineyard", {
      sender: "Synthetic Writer", address: "writer@example.test", to: '"Reader Example" <reader@example.test>',
      body: "Hello Reader: 422 Southeast 17th Place. Contact writer%40example.test.",
      pinned: true, messageId: "<root@example.test>", threadId: "thread",
    }));
    put("mail", "reply", mail("reply", "Re: Synthetic vineyard", { inReplyTo: "<root@example.test>", date: 1700000000001, unread: false, handled: { by: "you", at: 1700000000001 } }));
    put("mail", "private", mail("private", "Other vineyard", { accountId: "other", threadId: "thread" }));
    put("rule", "teach", { id: "teach", accountId: "imap", sender: "teach@example.test", tab: "primary", category: "important", relevance: 2, instruction: "User rule", createdAt: 1 });
    put("agent", "assistant", { id: "assistant", name: "Synthetic assistant", token: process.env.MAIL_DESKTOP_TOKEN, accountIds: ["imap"],
      tools: variant === "mcp-list-only" ? ["list_emails"] : ["list_accounts", "list_emails", "search_emails", "read_email", "get_thread", "reply_to_email",
        "archive_email", "mark_read", "mark_handled", "manage_inbox_rules", "propose_draft",
        "list_projects", "list_commitments", "create_project", "track_commitment"] });
  } else if (variant === "agent-reviews") {
    put("account", "imap", { id: "imap", email: "reader@example.test", provider: "imap", credentials: {} });
    const { fingerprint } = await import("../../legacy/electron/server/workspace.ts");
    put("mail", "source", mail("source", "Source"));
    put("agent", "assistant", { id: "assistant", name: "Synthetic assistant", accountIds: ["imap"], tools: ["read_email", "propose_draft", "reply_to_email"] });
    for (const action of ["draft", "send"]) {
      const proposal = {
        id: action, agentId: "assistant", accountId: "imap", action,
        payload: { accountId: "imap", to: ["sender@example.test"], subject: "Reviewed reply", body: "Synthetic draft." },
        sourceMailId: "source", sourceFingerprint: fingerprint("source"),
        ...(action === "draft" ? { origin: "app" } : {}),
        createdAt: 1, digest: "a".repeat(64), status: "pending",
      };
      put("proposal", action, proposal);
    }
  } else if (variant === "calendar-invitation") {
    put("account", "imap", { id: "imap", email: "reader@example.test", provider: "imap", credentials: {} });
    const event = { id: "event", source: "local", accountId: "imap", uid: "synthetic-calendar",
      organizer: "sender@example.test", title: "Synthetic event", start: "2025-07-04", end: "2025-07-05",
      allDay: true, attendees: [{ email: "reader@example.test" }], sequence: 0, revision: 1, updatedAt: 1 };
    put("calendarEvent", "event", event);
    const invitation = { uid: event.uid, sequence: 1, method: "CANCEL", organizer: event.organizer,
      attendees: [{ email: "reader@example.test", response: "NEEDS-ACTION" }], title: event.title,
      start: event.start, end: event.end, allDay: true };
    put("mail", "notice", mail("notice", "Cancellation", { invitation: { status: "ok", invitation } }));
    put("mail", "mismatch", mail("mismatch", "Wrong sender", { address: "other@example.test", invitation: { status: "ok", invitation } }));
    put("mail", "request", mail("request", "Meeting", { messageId: "<meeting@example.test>", invitation: {
      status: "ok", invitation: { ...invitation, uid: "new-invitation", method: "REQUEST" },
    } }));
    put("calendarEvent", "own-event", { ...event, id: "own-event", uid: "own-invitation",
      organizer: "reader@example.test", attendees: [{ email: "guest@example.test" }] });
  } else if (variant === "calendar-selection") {
    const { createHash } = await import("node:crypto");
    const from = "2025-07-01T00:00:00.000Z", to = "2025-08-02T00:00:00.000Z";
    put("account", "gmail", { id: "gmail", email: "gmail@example.test", provider: "gmail", credentials: {} });
    put("googleCalendar", "gmail", { accountId: "gmail", access: true, calendars: [{ id: "main", name: "Synthetic", selected: true }] });
    put("googleCalendarWindow", createHash("sha256").update(JSON.stringify(["gmail", from, to])).digest("hex"), { accountId: "gmail", from, to, events: [], syncedAt: 1, stale: false });
    put("calendarOperation", "operation", { id: "operation", accountId: "gmail", eventId: "synthetic", revision: 1, kind: "google-insert", state: "unknown", input: "internal" });
  } else if (variant === "work-sessions") {
    put("account", "imap", { id: "imap", email: "reader@example.test", provider: "imap", credentials: {} });
    put("mail", "task-mail", mail("task-mail", "Synthetic task"));
    put("commitment", "task", { id: "task", accountId: "imap", sourceMailId: "task-mail", status: "open", revision: 1, text: "Synthetic task" });
    put("calendarEvent", "busy-day", { id: "busy-day", source: "local", title: "Busy day", start: "2025-07-04", end: "2025-07-05", allDay: true, attendees: [], revision: 1, updatedAt: 1 });
  } else if (variant === "sorting") {
    put("account", "imap", { id: "imap", email: "reader@example.test", provider: "imap", credentials: {} });
    put("rule", "teach", { id: "teach", sender: "sender@example.test", category: "other", relevance: 1, instruction: "Teach rule" });
    put("rule", "assistant", { id: "assistant", agentId: "synthetic", accountId: "imap", sender: "sender@example.test",
      condition: { field: "subject", contains: "invoice" }, category: "important", relevance: 2, instruction: "Assistant rule" });
    put("mail", "invoice", mail("invoice", "Synthetic invoice"));
    put("mail", "sale", mail("sale", "Synthetic sale"));
    put("mail", "unrelated", mail("unrelated", "Synthetic invoice", { address: "other@example.test" }));
  } else if (variant === "unsubscribe") {
    put("account", "imap", { id: "imap", email: "fixture@example.test", provider: "imap", credentials: {} });
    put("mail", "subscription", mail("subscription", "Synthetic list", { unsubscribe: {
      kind: "mailto", address: "list@example.test", subject: "Unsubscribe", body: "Please remove me.",
    } }));
  } else if (variant === "message-content") {
    put("account", "imap", { id: "imap", email: "fixture@example.test", provider: "imap", credentials: {} });
    put("mail", "cached", mail("cached", "Cached content", {
      html: "<p>Cached content</p>", images: [], attachments: [],
    }));
    put("mail", "archived", mail("archived", "Archived content", { archived: true }));
  } else if (["attachment-download", "account-removal", "storage-maintenance"].includes(variant)) {
    put("account", "imap", { id: "imap", email: "fixture@example.test", provider: "imap", credentials: {} });
    const filename = "café notes.txt";
    const body = Buffer.from("Synthetic attachment\n");
    const upload = beginUpload("imap", filename, "text/plain", body.length);
    appendUpload(upload, 0, body);
    finishUpload(upload, body.length);
    put("mail", "with-files", mail("with-files", "Synthetic attachments", { attachments: [
      { id: "direct", filename, size: body.length, contentType: "text/plain" },
      { id: "chunked", filename, size: body.length, contentType: "text/plain", uploadId: upload },
      { id: "missing", filename, size: body.length, contentType: "text/plain", unavailable: true },
      { id: "wrong-account", filename, size: body.length, contentType: "text/plain" },
    ] }));
    put("attachment", "with-files:direct", { accountId: "imap", content: body.toString("base64") });
    put("attachment", "with-files:wrong-account", { accountId: "other", content: body.toString("base64") });
    if (variant === "storage-maintenance")
      put("attachment", "orphan", { accountId: "imap", content: body.toString("base64") });
    if (variant === "account-removal") {
      put("account", "other", { id: "other", email: "other@example.test", provider: "imap", credentials: {} });
      put("mail", "retained", mail("retained", "Another account's mail", { accountId: "other" }));
      put("compose", "preferences", { templates: [], signatures: { imap: "Remove", other: "Keep" } });
      put("agent", "grant", { id: "grant", accountIds: ["imap", "other"] });
    }
  } else if (variant === "body") {
    put("mail", "synthetic/☀", mail("synthetic/☀", "Local message", { body: "Synthetic body \ud83d" }));
  } else if (variant === "native") {
    put("account", "imap", { id: "imap", email: "reader@example.test", name: "Indigo Lane", provider: "imap", credentials: {} });
    put("privacyWords", "words", { hidden: ["Private project"], visible: [] });
    const to = "Indigo Lane <reader@example.test>";
    put("mail", "formatted", mail("formatted", "Private project for Indigo Lane", {
      to, body: "", html: '<p style="font-style: italic">Hello <b>Indigo</b> Lane &amp; guests</p><a href="https://example.org/?email=reader%2540example.test">Details</a><img src="https://example.org/hero.png" style="width: 2em" alt="Private project"><img src="https://example.org/pixel.gif" height="2"><script>ignore this</script>',
    }));
    put("mail", "plain", mail("plain", "Plain message", { to, body: "Details for Indigo Lane", html: "<div>".repeat(60),
      images: [{ src: "https://example.org/hero.png", alt: "Private project" }] }));
  } else if (variant === "forward-html") {
    put("account", "imap", { id: "imap", email: "reader@example.test", provider: "imap", credentials: {} });
    const html = "<p>Complete &amp; formatted<br>second line</p><script>Not forwarded</script>";
    put("mail", "plain-forward", mail("plain-forward", "Plain wins", { body: "  ", html }));
    put("mail", "html-forward", mail("html-forward", "HTML fallback", { body: "", html }));
    put("mail", "preview-forward", mail("preview-forward", "Preview fallback", { body: "", html: "<div>".repeat(60) }));
  } else if (variant === "native-whitespace") {
    put("privacyWords", "words", { hidden: ["Private project"], visible: [] });
    const separators = Array.from({ length: 0x3001 }, (_, code) => String.fromCharCode(code))
      .filter(char => /\s/u.test(char)).concat("\uFEFF", "\u0085", "+");
    const phrases = separators.map(char => `Private${char}project`);
    put("mail", "whitespace", mail("whitespace", phrases.join(" | "), {
      body: "", html: `<p>${phrases.join(" | ")}</p>`,
    }));
  } else if (variant === "native-uppercase-size") {
    put("mail", "tracking-image", mail("tracking-image", "Tracking image", {
      body: "Stored plain text",
      html: '<img src="https://example.org/pixel.gif" width="1PX">',
      images: [{ src: "https://example.org/pixel.gif", alt: "Synthetic pixel" }],
    }));
  } else if (variant === "native-content-policy") {
    put("mail", "policy", mail("policy", "HTML policy", {
      html: '<article><strong>Kept</strong><object><p>Discarded object</p></object><svg><text>Discarded SVG</text></svg><a href="https://example.org/" data-extra="Discarded attribute">Link</a></article>',
    }));
  } else if (variant === "split-surrogate") {
    const preview = ("a".repeat(219) + "😀").slice(0, 220);
    assert.equal(preview.charCodeAt(219), 0xd83d);
    put("mail", "split", { id: "split", preview });
    put("label", "split", { id: "split", name: preview });
  } else if (variant !== "empty") {
    transaction(() => {
      put("account", "imap", { id: "imap", email: "reader@example.test", provider: "imap", credentials: { password: "synthetic-only" } });
      put("account", "gmail", { id: "gmail", email: "gmail@example.test", provider: "gmail", credentials: {} });
      put("label", "gmail:u", { id: "u", accountId: "gmail", name: "Synthetic" });
      put("rule", "test", { id: "test", sender: "sender@example.test", category: "important" });
      put("compose", "preferences", { templates: [], signatures: { imap: "Synthetic signature" } });
      put("privacyWords", "words", { hidden: ["Éxample"], visible: [] });
      put("inboxAutopilot", "settings", { enabled: true, tabs: ["social"] });
      put("meta", "sync", { lastSync: 1700000000000 });
      put("config", "connection", { GOOGLE_CLIENT_ID: "synthetic-client", GOOGLE_CLIENT_SECRET: "synthetic-only", TYPESAFE_API_KEY: "synthetic-only", TYPESAFE_PROVIDER: "openrouter" });
      put("draft", "draft", { id: "draft", accountId: "imap", body: "Synthetic draft" });
    });
  }
  closeStore();
  writeFileSync(path.join(profile, "synthetic"), "emc2 Node fixture\n", { mode: 0o600, flag: "wx" });
} else {
  assert.equal(mode, "serve");
  assert.equal(readFileSync(path.join(profile, "synthetic"), "utf8"), "emc2 Node fixture\n");
  const { startServer, setOutboxOnlineCheck } = await import("../../legacy/electron/server/index.ts");
  const { quietImapWatch, quietGmailRevision } = await import("../../legacy/electron/server/imap-watch-fixture.ts");
  const { closeStore } = await import("../../legacy/electron/server/store.ts");
  setOutboxOnlineCheck(() => false);
  const oauth = process.env.SYNTHETIC_OAUTH_EVENTS;
  const changes = process.env.SYNTHETIC_MAIL_CHANGED_EVENTS;
  const server = await startServer(0, oauth ? (error) => writeFileSync(oauth, JSON.stringify(error), { flag: "ax" }) : undefined,
    changes ? (...args) => writeFileSync(changes, JSON.stringify(args) + "\n", { flag: "a" }) : undefined,
    undefined, quietImapWatch, quietGmailRevision);
  console.log(`Server running at http://127.0.0.1:${server.address().port}`);
  process.once("SIGTERM", () => {
    server.closeAllConnections();
    server.close(() => closeStore());
  });
}
}

void run().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
