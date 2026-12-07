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
if (mode === "seed") {
  mkdirSync(profile, { mode: 0o700 });
  const { closeStore, put, transaction } = await import("../../server/store.ts");
  if (process.argv[4] === "split-surrogate") {
    const preview = ("a".repeat(219) + "😀").slice(0, 220);
    assert.equal(preview.charCodeAt(219), 0xd83d);
    put("mail", "split", { id: "split", preview });
    put("label", "split", { id: "split", name: preview });
  } else if (process.argv[4] !== "empty") {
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
