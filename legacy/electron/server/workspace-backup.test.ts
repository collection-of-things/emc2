import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { request as httpRequest } from "node:http";
import { DatabaseSync } from "node:sqlite";
import { createCipheriv, randomBytes, scryptSync } from "node:crypto";
import type { AutoLabel } from "../shared/auto-labels.js";
import packageInfo from "../../../package.json" with { type: "json" };
import { quietImapWatch } from "./imap-watch-fixture.js";

test("encrypted workspace backup and non-destructive restore, synthetic only", { timeout: 90000 }, async t => {
  const directory = mkdtempSync(path.join(tmpdir(), "emc2-backup-test-"));
  process.env.MAIL_DATA_DIR = directory;
  process.env.MAIL_CONFIG_PATH = path.join(directory, "absent.env");
  const store = await import("./store.js");
  const backup = await import("./workspace-backup.js");
  const password = "synthetic backup passphrase";
  const synthetic = { id: "a", email: "synthetic@example.test", provider: "imap" as const, credentials: { password: "EXCLUDED-CREDENTIAL" } };
  store.put("account", "a", synthetic);
  store.put("config", "config", { TYPESAFE_API_KEY: "EXCLUDED-API-KEY" });
  store.put("agent", "agent", { id: "agent", name: "Synthetic", token: "EXCLUDED-AGENT-TOKEN", createdAt: 1, accountIds: ["a"], tools: [] });
  store.put("mcp", "settings", { enabled: false, allowSending: false, token: "EXCLUDED-MCP-TOKEN" } as never);
  const mail = { id: "a:1", accountId: "a", remoteId: "1", sender: "Synthetic", address: "sender@example.test", to: "synthetic@example.test", subject: "EXCLUDED-MAIL-SUBJECT", preview: "EXCLUDED-PREVIEW", body: "EXCLUDED-CACHED-BODY", date: 1, unread: true, pinned: true, category: "important" as const, relevance: 1 as const, reason: "Synthetic", archived: false, snoozedUntil: 1234567, handled: { at: 2, by: "autopilot" as const, reason: "Inbox autopilot: Newsletter mail" } };
  store.put("mail", mail.id, mail);
  store.put("commitment", "c", { id: "c", accountId: "a", sourceMailId: mail.id, text: "Synthetic work", reason: "Explicit", status: "needs-work", evidenceMailIds: [mail.id], revision: 1, updatedAt: 1, history: [] });
  store.put("project", "p", { id: "p", name: "Synthetic project", sourceMailIds: [mail.id], accountIds: ["a"], crossAccountConfirmed: false, revision: 1, updatedAt: 1 });
  store.put("decision", "d", { id: "d", projectId: "p", text: "Synthetic decision", sourceMailIds: [mail.id], createdAt: 1 });
  store.put("rule", "r", { id: "r", accountId: "a", sender: "sender@example.test", instruction: "Synthetic rule", category: "important", relevance: 1 });
  const draftId = "bc82c740-46ee-4c0a-b24b-d216c92cf909";
  store.put("draft", draftId, { id: draftId, accountId: "a", to: "" as unknown as string[], subject: "Synthetic draft", body: "SYNTHETIC-LOCAL-TEXT", sendUnknown: true, revision: 2, updatedAt: 1 });
  store.put("compose", "preferences", { templates: [{ id: "t", name: "Synthetic", subject: "Template", body: "Template text" }], signatures: { a: "Synthetic signature" } });
  store.put("proposal", "proposal", { id: "proposal", agentId: "agent", accountId: "a", action: "read", payload: { mailId: mail.id }, digest: "synthetic", createdAt: 1, status: "pending" });
  const payload = backup.captureBackup();
  let file = "";
  await t.test("allowlist excludes secrets and cached message text", () => {
    const plain = JSON.stringify(payload);
    for (const marker of ["EXCLUDED-CREDENTIAL", "EXCLUDED-API-KEY", "EXCLUDED-AGENT-TOKEN", "EXCLUDED-MCP-TOKEN", "EXCLUDED-CACHED-BODY", "EXCLUDED-MAIL-SUBJECT", "EXCLUDED-PREVIEW"])
      assert.ok(!plain.includes(marker), marker);
    assert.ok(plain.includes("SYNTHETIC-LOCAL-TEXT"));
    assert.equal(payload.manifest.counts.workspaceMailState, 1);
    assert.equal(payload.manifest.appVersion, packageInfo.version);
    assert.deepEqual((payload.records.find(row => row.kind === "draft")!.value as { to: string[] }).to, [""]);
  });
  await t.test("imported calendar metadata cannot authorize outgoing RSVP", () => {
    const untrusted = structuredClone(payload);
    const row = untrusted.records.find(row => row.kind === "draft")!;
    row.id = "76c4a867-2cdb-4dfc-890c-dac7152e6b9a";
    row.value = { ...(row.value as object), id: row.id,
      invitation: { uid: "forged", sequence: 0, method: "REPLY", organizer: "organizer@example.test", attendees: [{ email: synthetic.email, response: "DECLINED" }], title: "Meeting", start: "2026-10-30T10:00:00.000Z", end: "2026-10-30T11:00:00.000Z", allDay: false },
      calendarContext: { eventId: "existing-event", revision: 1 } };
    backup.mergeBackup(untrusted, true);
    const restored = store.get("draft", row.id)!;
    assert.equal(restored.invitation, undefined);
    assert.equal(restored.calendarContext, undefined);
    assert.equal(restored.body, "SYNTHETIC-LOCAL-TEXT");
    assert.equal(restored.sendUnknown, true);
    store.remove("draft", row.id);
  });
  await t.test("round trip authenticates manifest and every local record", async () => {
    file = await backup.sealBackup(payload, password);
    assert.ok(!file.includes("SYNTHETIC-LOCAL-TEXT"));
    assert.deepEqual(await backup.openBackup(file, password), payload);
    assert.notEqual(await backup.sealBackup(payload, password), file);
  });
  await t.test("older encrypted backups without inbox counts still restore", async () => {
    const legacy = structuredClone(payload);
    delete legacy.manifest.counts.autoLabel;
    delete legacy.manifest.counts.inboxTabOverride;
    const opened = await backup.openBackup(await backup.sealBackup(legacy, password), password);
    assert.deepEqual(opened, legacy);
    store.remove("rule", "r");
    assert.equal(backup.mergeBackup(opened, true).added.rule, 1);
    assert.equal(store.get("rule", "r")?.instruction, "Synthetic rule");
  });
  await t.test("large draft payload round trips within the file limit", async () => {
    const large = structuredClone(payload);
    const draft = large.records.find(row => row.kind === "draft")!;
    draft.value = { ...(draft.value as object), body: "Synthetic large draft. ".repeat(30000) };
    const encrypted = await backup.sealBackup(large, password);
    assert.deepEqual(await backup.openBackup(encrypted, password), large);
  });
  await t.test("wrong passphrase, tampered ciphertext and truncation fail closed", async () => {
    await assert.rejects(backup.openBackup(file, "wrong synthetic password"), /Wrong passphrase or damaged/);
    const envelope = JSON.parse(file);
    const data = Buffer.from(envelope.data, "base64"); data[0] ^= 1;
    await assert.rejects(backup.openBackup(JSON.stringify({ ...envelope, data: data.toString("base64") }), password), /Wrong passphrase or damaged/);
    await assert.rejects(backup.openBackup(file.slice(0, -30), password), /Wrong passphrase or damaged/);
    await assert.rejects(backup.openBackup(JSON.stringify({ ...envelope, version: 2 }), password), /Unsupported backup format/);
    await assert.rejects(backup.openBackup(JSON.stringify({ ...envelope, kdf: { ...envelope.kdf, N: 2 ** 30 } }), password), /damaged/);
  });
  await t.test("newer authenticated payload version and malformed counts rejected", async () => {
    const envelope = JSON.parse(file);
    const key = scryptSync(password, Buffer.from(envelope.kdf.salt, "base64"), 32, { N: 131072, r: 8, p: 1, maxmem: 256 * 1024 * 1024 });
    const iv = randomBytes(12);
    const cipher = createCipheriv("aes-256-gcm", key, iv); cipher.setAAD(Buffer.from("emc2-workspace-backup:1"));
    const ciphertext = Buffer.concat([cipher.update(JSON.stringify({ ...payload, manifest: { ...payload.manifest, formatVersion: 2 } })), cipher.final()]);
    await assert.rejects(backup.openBackup(JSON.stringify({ ...envelope, iv: iv.toString("base64"), data: ciphertext.toString("base64"), tag: cipher.getAuthTag().toString("base64") }), password), /Unsupported backup format/);
    assert.throws(() => backup.mergeBackup({ ...payload, manifest: { ...payload.manifest, counts: {} } }), /damaged/);
  });
  await t.test("preview changes nothing, existing records win", () => {
    const result = backup.mergeBackup(payload);
    assert.equal(result.skipped.commitment, 1);
    assert.equal(result.skipped.template, 1);
    assert.equal(result.skipped.workspaceMailState, 1);
    backup.mergeBackup(payload, true);
    assert.equal(store.get("proposal", "proposal")!.status, "pending", "existing history retained");
    assert.equal(store.all("draft").length, 1);
  });
  await t.test("account remapping, merged preferences and deferred flags", () => {
    for (const kind of ["commitment", "project", "decision", "draft", "rule", "proposal"] as const)
      for (const value of store.all(kind)) store.remove(kind, value.id);
    store.remove("mail", mail.id); store.remove("account", "a"); store.remove("compose", "preferences");
    const missing = backup.mergeBackup(payload);
    assert.equal(missing.missingAccounts, 1);
    assert.throws(() => backup.mergeBackup(payload, true), /Connect each backup account/);
    assert.equal(store.all("commitment").length, 0);
    store.put("account", "b", { ...synthetic, id: "b" });
    store.put("compose", "preferences", { templates: [{ id: "other", name: "Keep", subject: "", body: "" }], signatures: {} });
    const result = backup.mergeBackup(payload, true);
    assert.equal(result.missingAccounts, 0);
    assert.equal(store.get("commitment", "c")!.accountId, "b");
    assert.equal(store.get("commitment", "c")!.sourceMailId, "b:1");
    assert.equal(store.get("proposal", "proposal")!.status, "unknown");
    assert.equal(store.get("draft", draftId)!.sendUnknown, true);
    assert.deepEqual(store.get("compose", "preferences")!.templates.map(t => t.id), ["other", "t"]);
    assert.equal(store.get("compose", "preferences")!.signatures.b, "Synthetic signature");
    assert.ok(store.get("workspaceMailState", "b:1"));
    store.put("mail", "b:1", { ...mail, id: "b:1", accountId: "b", pinned: false, snoozedUntil: null });
    assert.equal(store.get("mail", "b:1")!.pinned, true);
    assert.equal(store.get("mail", "b:1")!.snoozedUntil, 1234567);
    assert.equal(store.get("workspaceMailState", "b:1"), undefined);
    store.put("mail", "b:1", { ...store.get("mail", "b:1")!, pinned: false, snoozedUntil: null });
    assert.equal(store.get("mail", "b:1")!.pinned, false, "later local edits preserved");
  });
  await t.test("account prefix remapping resolves the first listed exact account", () => {
    store.remove("commitment", "c");
    store.put("account", "prefix", { id: "prefix", email: "prefix@example.test", provider: "imap", credentials: {} });
    const ambiguous = structuredClone(payload);
    ambiguous.accounts = [
      { id: "a:b", email: "prefix@example.test", provider: "imap" },
      { id: "a", email: synthetic.email, provider: "imap" },
    ];
    const row = ambiguous.records.find(candidate => candidate.kind === "commitment")!;
    row.value = { ...(row.value as object), sourceMailId: "a:b:1", evidenceMailIds: ["a:b:1"] };
    backup.mergeBackup(ambiguous, true);
    assert.equal(store.get("commitment", "c")!.sourceMailId, "prefix:1");
    assert.deepEqual(store.get("commitment", "c")!.evidenceMailIds, ["prefix:1"]);
    store.remove("commitment", "c");
    store.remove("account", "prefix");
  });
  await t.test("reordered accounts keep the first listed prefix", () => {
    store.remove("commitment", "c");
    store.put("account", "prefix", { id: "prefix", email: "prefix@example.test", provider: "imap", credentials: {} });
    const reordered = structuredClone(payload);
    reordered.accounts = [
      { id: "a", email: synthetic.email, provider: "imap" },
      { id: "a:b", email: "prefix@example.test", provider: "imap" },
    ];
    const row = reordered.records.find(candidate => candidate.kind === "commitment")!;
    row.value = { ...(row.value as object), sourceMailId: "a:b:1", evidenceMailIds: ["a:b:1"] };
    backup.mergeBackup(reordered, true);
    assert.equal(store.get("commitment", "c")!.sourceMailId, "b:b:1");
    assert.deepEqual(store.get("commitment", "c")!.evidenceMailIds, ["b:b:1"]);
    store.remove("commitment", "c");
    store.remove("account", "prefix");
  });
  await t.test("Unicode prefixes remap and unknown references stay unchanged", () => {
    store.remove("commitment", "c");
    store.put("account", "unicode", { id: "unicode", email: "unicode@example.test", provider: "imap", credentials: {} });
    const unicode = structuredClone(payload);
    unicode.accounts = [
      { id: "a", email: synthetic.email, provider: "imap" },
      { id: "méil", email: "unicode@example.test", provider: "imap" },
    ];
    const row = unicode.records.find(candidate => candidate.kind === "commitment")!;
    row.value = { ...(row.value as object), sourceMailId: "méil:7", evidenceMailIds: ["méil:7", "unknown:9"] };
    backup.mergeBackup(unicode, true);
    const saved = store.get("commitment", "c")!;
    assert.equal(saved.sourceMailId, "unicode:7");
    assert.deepEqual(saved.evidenceMailIds, ["unicode:7", "unknown:9"]);
    store.remove("commitment", "c");
    store.remove("account", "unicode");
  });
  await t.test("colon-heavy references remap across typed fields on preview and restore", () => {
    store.put("account", "prefix", { id: "prefix", email: "prefix@example.test", provider: "imap", credentials: {} });
    const source = `a:branch:${"part:".repeat(100)}mail`;
    const destination = `b:${"part:".repeat(100)}mail`;
    const unknown = `unknown:${"part:".repeat(100)}mail`;
    const incoming = structuredClone(payload);
    incoming.accounts = [
      { id: "a:branch", email: synthetic.email, provider: "imap" },
      { id: "a", email: "prefix@example.test", provider: "imap" },
    ];
    const included = ["project", "decision", "rule", "proposal", "workspaceMailState"];
    incoming.records = incoming.records.filter(row => included.includes(row.kind));
    for (const row of incoming.records) {
      row.id = row.kind === "workspaceMailState" ? source : `colon-${row.kind}`;
      row.value = { ...(row.value as object), id: row.id };
      if (row.kind === "project") row.value = { ...(row.value as object), accountIds: ["a:branch"], sourceMailIds: [source, unknown], name: source };
      if (row.kind === "decision") row.value = { ...(row.value as object), projectId: "colon-project", sourceMailIds: [source, unknown] };
      if (row.kind === "rule") row.value = { ...(row.value as object), accountId: "a:branch", excludedMailIds: [source, unknown] };
      if (row.kind === "proposal") row.value = { ...(row.value as object), accountId: "a:branch", sourceMailId: source, payload: { mailId: source } };
      if (row.kind === "workspaceMailState") row.value = { ...(row.value as object), accountId: "a:branch" };
    }
    incoming.manifest.counts = Object.fromEntries(Object.keys(payload.manifest.counts).map(kind => [kind, incoming.records.filter(row => row.kind === kind).length]));
    try {
      const preview = backup.mergeBackup(incoming);
      assert.equal(preview.missingAccounts, 0);
      for (const kind of included) assert.equal(preview.added[kind], 1, kind);
      assert.equal(store.get("project", "colon-project"), undefined);
      assert.equal(store.get("workspaceMailState", destination), undefined);
      backup.mergeBackup(incoming, true);
      assert.deepEqual(store.get("project", "colon-project")!.sourceMailIds, [destination, unknown]);
      assert.deepEqual(store.get("project", "colon-project")!.accountIds, ["b"]);
      assert.equal(store.get("project", "colon-project")!.name, source);
      assert.deepEqual(store.get("decision", "colon-decision")!.sourceMailIds, [destination, unknown]);
      assert.deepEqual(store.get("rule", "colon-rule")!.excludedMailIds, [destination, unknown]);
      assert.equal(store.get("rule", "colon-rule")!.accountId, "b");
      assert.equal(store.get("proposal", "colon-proposal")!.sourceMailId, destination);
      assert.deepEqual(store.get("proposal", "colon-proposal")!.payload, { mailId: destination });
      assert.equal(store.get("proposal", "colon-proposal")!.status, "unknown");
      assert.equal(store.get("workspaceMailState", destination)!.accountId, "b");
      assert.equal(store.get("workspaceMailState", destination)!.id, destination);
    } finally {
      for (const kind of ["project", "decision", "rule", "proposal"] as const) store.remove(kind, `colon-${kind}`);
      store.remove("workspaceMailState", destination);
      store.remove("account", "prefix");
    }
  });
  await t.test("oversized identifiers fail before prefix work becomes unbounded", () => {
    const wide = structuredClone(payload);
    wide.accounts = Array.from({ length: 101 }, (_, index) => ({
      id: String(index).padStart(3, "0") + "x".repeat(1997),
      email: `synthetic-${index}@example.test`,
      provider: "imap" as const,
    }));
    assert.throws(() => backup.mergeBackup(wide), /account identifiers exceed/);
    const many = structuredClone(payload);
    const project = many.records.find(row => row.kind === "project")!;
    project.value = { ...(project.value as object), sourceMailIds: Array.from({ length: 5000 }, () => "a:" + "x".repeat(1998)) };
    assert.throws(() => backup.mergeBackup(many), /references exceed safe limits/);
  });
  await t.test("write failure rolls back the entire merge", () => {
    store.remove("commitment", "c"); store.remove("project", "p");
    const db = new DatabaseSync(path.join(directory, "mail.sqlite"));
    db.exec("CREATE TRIGGER synthetic_failure BEFORE INSERT ON records WHEN NEW.kind='project' BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END");
    assert.throws(() => backup.mergeBackup(payload, true), /synthetic failure/);
    assert.equal(store.get("commitment", "c"), undefined);
    assert.equal(store.get("project", "p"), undefined);
    db.exec("DROP TRIGGER synthetic_failure"); db.close();
  });
  await t.test("export rejects retained account references without identity hints", () => {
    const account = store.get("account", "b")!;
    store.remove("account", "b");
    assert.throws(() => backup.captureBackup(), /retained work for a removed account/);
    store.put("account", "b", account);
  });
  await t.test("preview and import enforce deduplicated destination quotas atomically", () => {
    const beforeDrafts = store.all("draft");
    const beforeCompose = store.get("compose", "preferences")!;
    const makePayload = (kind: "draft" | "template", total: number) => {
      const source = payload.records.find(row => row.kind === kind)!;
      const records = Array.from({ length: total }, (_, i) => ({ kind, id: `quota-${kind}-${i}`, value: { ...(source.value as object), id: `quota-${kind}-${i}` } }));
      return { ...payload, records, manifest: { ...payload.manifest, counts: Object.fromEntries(Object.keys(payload.manifest.counts).map(name => [name, name === kind ? total : 0])) } };
    };
    for (const kind of ["draft", "template"] as const) {
      const incoming = makePayload(kind, kind === "draft" ? 100 : 50);
      const before = JSON.stringify({ drafts: store.all("draft"), compose: store.get("compose", "preferences") });
      for (const commit of [false, true]) {
        assert.throws(() => backup.mergeBackup(incoming, commit), /limit/);
        assert.equal(JSON.stringify({ drafts: store.all("draft"), compose: store.get("compose", "preferences") }), before);
      }
    }
    // Exact duplicates at the limit remain admissible; new records after preview
    // are counted again by the import transaction.
    for (const draft of beforeDrafts) store.remove("draft", draft.id);
    const incoming = makePayload("draft", 100);
    assert.equal(backup.mergeBackup(incoming).added.draft, 100);
    store.put("draft", "extra", { ...beforeDrafts[0], id: "extra" });
    assert.throws(() => backup.mergeBackup(incoming, true), /limit/);
    store.remove("draft", "extra");
    backup.mergeBackup(incoming, true);
    assert.equal(backup.mergeBackup(incoming).skipped.draft, 100);
    for (const draft of store.all("draft")) store.remove("draft", draft.id);
    for (const draft of beforeDrafts) store.put("draft", draft.id, draft);
    store.put("compose", "preferences", beforeCompose);
  });
  await t.test("API requires preview receipt before merge", async () => {
    process.env.MAIL_DESKTOP_TOKEN = "synthetic-backup-desktop";
    // No connected accounts means startup cannot contact a live provider.
    store.remove("account", "b");
    const backend = await import("./index.js");
    const server = await backend.startServer(0, undefined, undefined, undefined, quietImapWatch);
    const port = (server.address() as { port: number }).port;
    const base = `http://127.0.0.1:${port}`;
    const desktop = { "x-desktop-token": "synthetic-backup-desktop", "content-type": "application/json" };
    const state = await (await fetch(`${base}/api/state`, { headers: desktop })).json() as { csrf: string };
    const headers = { ...desktop, "x-csrf-token": state.csrf };
    const post = async (action: string, extra = {}, override = {}) => fetch(`${base}/api/workspace-backup/${action}`, { method: "POST", headers: { ...headers, ...override }, body: JSON.stringify({ file, passphrase: password, ...extra }) });
    try {
      assert.equal((await post("import")).status, 400);
      const preview = await (await post("preview")).json() as { previewToken: string };
      assert.equal((await post("export", {}, { "x-desktop-token": "wrong" })).status, 403);
      assert.equal((await post("export", {}, { "x-csrf-token": "wrong" })).status, 403);
      assert.equal((await post("export", {}, { origin: "https://untrusted.example.test" })).status, 403);
      // Node fetch overwrites Host; use the existing raw-HTTP test pattern.
      const hostStatus = await new Promise<number | undefined>((resolve, reject) => {
        const request = httpRequest(`${base}/api/workspace-backup/export`, { method: "POST", headers: { ...headers, Host: "untrusted.example.test" } }, response => {
          response.resume(); response.on("end", () => resolve(response.statusCode));
        });
        request.on("error", reject); request.end(JSON.stringify({ passphrase: password }));
      });
      assert.equal(hostStatus, 403);
      assert.equal((await post("export")).status, 400, "retained work without a connected identity cannot be exported");
      const badJson = await fetch(`${base}/api/workspace-backup/import`, { method: "POST", headers, body: '{"passphrase":"SYNTHETIC-DO-NOT-ECHO"' });
      assert.equal(badJson.status, 400);
      assert.ok(!(await badJson.text()).includes("SYNTHETIC-DO-NOT-ECHO"));
      store.put("account", "b", { ...synthetic, id: "b" });
      assert.equal((await post("import", { previewToken: preview.previewToken })).status, 200);

      assert.equal((await post("import", { previewToken: preview.previewToken })).status, 400);
    } finally { await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve())); }
  });
  await t.test("encrypted inbox round trip restores only exact accounts and cached messages without provider calls", async () => {
    const source = { ...synthetic, id: "inbox:old", email: "inbox@example.test", name: "Source Work",
      credentials: { ...synthetic.credentials, imapHost: "imap.example.test", username: "EXCLUDED-LOGIN" } };
    const label: AutoLabel = {
      id: "d40291c9-dbb8-4d99-a9a6-174339310aa1", revision: "53c3b171-68b7-4942-9ba5-f7f93512d637",
      accountId: source.id, name: "Synthetic filter", match: { kind: "filter", query: 'AcCoUnT:"inbox:old" subject:updates' },
      tab: "updates", createdAt: 20,
    };
    const ai: AutoLabel = { ...label, id: "eb837562-cb29-407f-910d-427955dbb503", revision: "405c98d1-28bf-4def-a581-9970f1dbb0d5",
      name: "Synthetic AI", match: { kind: "ai", prompt: "Is this an update?" }, tab: null, createdAt: 21 };
    const message = { ...mail, id: `${source.id}:20:1`, accountId: source.id, remoteId: "20:1", pinned: undefined,
      handled: undefined, snoozedUntil: null, inboxTabOverride: "primary" as const,
      autoLabels: [{ id: label.id, tab: label.tab, createdAt: label.createdAt }], autoLabelsPending: [ai.revision] };
    store.put("account", source.id, source);
    for (const value of [label, ai]) store.put("autoLabel", value.id, value);
    store.put("mail", message.id, message);
    const inbox = backup.captureBackup();
    inbox.records = inbox.records.filter(row => row.kind === "autoLabel" || row.kind === "inboxTabOverride");
    for (const kind of Object.keys(inbox.manifest.counts)) inbox.manifest.counts[kind] = inbox.records.filter(row => row.kind === kind).length;
    const plain = JSON.stringify(inbox);
    for (const marker of ["imap.example.test", "EXCLUDED-LOGIN", "EXCLUDED-CREDENTIAL", "EXCLUDED-CACHED-BODY",
      "EXCLUDED-MAIL-SUBJECT", "autoLabelsPending", "autoLabels\""]) assert.ok(!plain.includes(marker), marker);
    const encrypted = await backup.sealBackup(inbox, password);
    const opened = await backup.openBackup(encrypted, password);
    assert.deepEqual(opened, inbox);
    for (const value of [label, ai]) store.remove("autoLabel", value.id);
    store.remove("mail", message.id);
    store.remove("account", source.id);

    const { providers } = await import("./providers.js");
    const { autoLabelMatcher } = await import("./auto-labels.js");
    const providerCalls = Object.fromEntries((["list", "sent", "search", "content", "images", "update", "send"] as const)
      .map(method => [method, t.mock.method(providers.imap, method, () => {
        throw new Error("Restore must not call a provider");
      })]));
    const target = { ...source, id: "inbox:new", name: "Destination Work" };
    const cached = { ...message, id: `${target.id}:19:8`, accountId: target.id,
      inboxTabOverride: undefined, autoLabels: undefined, autoLabelsPending: undefined };
    store.put("account", target.id, { ...target, credentials: { ...target.credentials, imapHost: "other.example.test" } });
    store.put("mail", cached.id, cached);
    const wrongAccount = backup.mergeBackup(opened, true);
    assert.equal(wrongAccount.missingAccounts, 0);
    assert.equal(wrongAccount.skipped.autoLabel, 2);
    assert.equal(wrongAccount.skipped.inboxTabOverride, 1);
    assert.equal(wrongAccount.inboxSkipped.account, 3);
    assert.equal(store.get("mail", cached.id)?.inboxTabOverride, undefined);
    assert.equal(store.get("autoLabel", label.id), undefined);

    store.put("account", target.id, target);
    const renamedFilter = structuredClone(opened);
    const nameRule = { ...label, match: { kind: "filter" as const, query: '-account:"Source Work"' } };
    renamedFilter.records.find(row => row.id === label.id)!.value = nameRule;
    assert.equal(autoLabelMatcher([nameRule], [source]).local(message).length, 0, "the source display name excluded this account");
    const unsafeFilter = backup.mergeBackup(renamedFilter);
    assert.equal(unsafeFilter.added.autoLabel, 1);
    assert.equal(unsafeFilter.skipped.autoLabel, 1);
    assert.equal(unsafeFilter.inboxSkipped.filter, 1);
    store.put("mail", cached.id, { ...cached, accountId: "wrong-account" });
    const wrongMessage = backup.mergeBackup(opened);
    assert.equal(wrongMessage.inboxSkipped.message, 1);
    store.remove("mail", cached.id);
    const missingMessage = backup.mergeBackup(opened);
    assert.equal(missingMessage.added.autoLabel, 2);
    assert.equal(missingMessage.skipped.inboxTabOverride, 1);
    assert.equal(missingMessage.inboxSkipped.message, 1);
    assert.equal(store.get("autoLabel", label.id), undefined, "preview is read only");
    store.put("mail", cached.id, cached);
    const duplicate = { ...cached, id: `${target.id}:${message.remoteId}` };
    store.put("mail", duplicate.id, duplicate);
    assert.equal(backup.mergeBackup(opened).inboxSkipped.message, 1, "duplicate provider identities are ambiguous");
    store.remove("mail", duplicate.id);

    const result = backup.mergeBackup(opened, true);
    assert.equal(result.added.autoLabel, 2);
    assert.equal(result.added.inboxTabOverride, 1, "restore the current provider UID even when the cached row kept its old ID");
    const restoredLabel = store.get("autoLabel", label.id)!;
    assert.equal(autoLabelMatcher([label], [source]).local({ ...message, subject: "Updates" }).length, 1);
    assert.equal(autoLabelMatcher([restoredLabel], [target]).local({ ...cached, subject: "Updates" }).length, 1,
      "the restored label still matches after its account ID changes");
    assert.deepEqual(restoredLabel, { ...label, accountId: target.id, match: { kind: "filter", query: 'account:"inbox:new" subject:updates' } });
    assert.deepEqual(store.get("autoLabel", ai.id), { ...ai, accountId: target.id });
    assert.deepEqual(store.get("mail", cached.id), { ...JSON.parse(JSON.stringify(cached)), inboxTabOverride: "primary" });

    const edited = { ...label, accountId: target.id, match: { kind: "filter" as const, query: "subject:local" } };
    store.put("autoLabel", label.id, edited);
    store.put("mail", cached.id, { ...cached, inboxTabOverride: null });
    const conflicts = backup.mergeBackup(opened, true);
    assert.equal(conflicts.skipped.autoLabel, 2);
    assert.equal(conflicts.skipped.inboxTabOverride, 1);
    assert.equal(conflicts.inboxSkipped.local, 3);
    assert.deepEqual(store.get("autoLabel", label.id), edited);
    assert.equal(store.get("mail", cached.id)?.inboxTabOverride, null);
    const malformed = structuredClone(opened);
    const override = malformed.records.find(row => row.kind === "inboxTabOverride")!;
    override.value = { ...(override.value as object), tab: "invalid" };
    assert.throws(() => backup.mergeBackup(malformed, true));
    const envelope = JSON.parse(encrypted);
    const data = Buffer.from(envelope.data, "base64"); data[0] ^= 1;
    await assert.rejects(backup.openBackup(JSON.stringify({ ...envelope, data: data.toString("base64") }), password)
      .then(payload => backup.mergeBackup(payload, true)), /Wrong passphrase or damaged/);
    assert.deepEqual(store.get("autoLabel", label.id), edited);
    assert.equal(store.get("mail", cached.id)?.inboxTabOverride, null);
    for (const [method, mock] of Object.entries(providerCalls)) assert.equal(mock.mock.callCount(), 0, method);
  });
  store.closeStore();
  rmSync(directory, { recursive: true, force: true });
});
