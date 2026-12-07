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
  const { closeStore, get, put, remove, transaction } = await import("../../server/store.ts");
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
  } else if (variant === "draft-reads" || variant === "draft-mutations") {
    put("account", "first", { id: "first", email: "first@example.test", provider: "imap", credentials: {} });
    put("account", "second", { id: "second", email: "second@example.test", provider: "imap", credentials: {} });
    for (const [suffix, accountId, updatedAt] of [[1, "first", 10], [2, "first", 20], [3, "first", 20], [4, "second", 40]]) {
      const id = `01000000-0000-4000-8000-00000000000${suffix}`;
      put("draft", id, {
        id, accountId, revision: 1, updatedAt, to: "reader@example.test", cc: [], subject: "Synthetic draft",
        body: " \uFEFF" + "x".repeat(198) + "\n\t😀 private end",
        sendUnknown: suffix === 2, bcc: ["bcc@example.test"], attachments: [{ filename: "synthetic.txt", contentType: "text/plain", content: "c3ludGhldGlj" }],
      });
    }
    if (variant === "draft-mutations") {
      put("outbox", "02000000-0000-4000-8000-000000000001", {
        id: "02000000-0000-4000-8000-000000000001", state: "unknown",
        sourceDraftId: "01000000-0000-4000-8000-000000000003", sourceRevision: 1,
        accountId: "first", createdAt: 1, updatedAt: 1, dueAt: 1, review: true,
      });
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
      put("account", "gmail", { id: "gmail", email: "gmail@example.test", provider: "gmail", credentials: { refreshToken: "synthetic-only" } });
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
  const { startServer, setOutboxOnlineCheck } = await import("../../server/index.ts");
  const { quietImapWatch, quietGmailRevision } = await import("../../server/imap-watch-fixture.ts");
  const { closeStore } = await import("../../server/store.ts");
  setOutboxOnlineCheck(() => false);
  const server = await startServer(0, undefined, undefined, undefined, quietImapWatch, quietGmailRevision);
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
