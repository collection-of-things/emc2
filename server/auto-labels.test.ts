import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import type { AutoLabel, AutoLabelDefinition, AutoLabelPreview, AutoLabelRun } from "../shared/auto-labels.js";
import type { Mail } from "../shared/types.js";

test("Inbox moves and Auto Labels stay local, account scoped and correct across sync", async t => {
  const directory = mkdtempSync(path.join(tmpdir(), "emc2-auto-labels-"));
  process.env.MAIL_DATA_DIR = directory;
  process.env.MAIL_DATA_KEY = Buffer.alloc(32, 15).toString("base64");
  process.env.MAIL_CONFIG_PATH = path.join(directory, "synthetic-settings.env");
  process.env.MAIL_DESKTOP_TOKEN = "synthetic-auto-label-test";
  const store = await import("./store.js");
  const { providers } = await import("./providers.js");
  const { startServer, syncMail } = await import("./index.js");
  const { correspondents, inboxDecision, inboxTab, protectCorrespondent } = await import("../shared/inbox-tabs.js");
  const server = await startServer(0);
  t.after(async () => {
    delete process.env.TYPESAFE_API_KEY;
    delete process.env.TYPESAFE_ENDPOINT;
    await new Promise<void>(resolve => server.close(() => resolve()));
    store.closeStore();
    rmSync(directory, { recursive: true, force: true });
  });
  const address = server.address();
  assert.ok(address && typeof address === "object");
  const base = `http://127.0.0.1:${address.port}/api`;
  const http = globalThis.fetch.bind(globalThis);
  const headers = { "Content-Type": "application/json", "X-Desktop-Token": "synthetic-auto-label-test" };
  const { csrf } = await (await http(`${base}/csrf`, { headers })).json() as { csrf: string };
  const call = (url: string, method: string, body: object) => http(`${base}${url}`, {
    method, body: JSON.stringify(body), headers: { ...headers, "X-CSRF-Token": csrf },
  });
  const mail = (accountId: string, remoteId: string, subject: string, from = "ci@forge.example.test"): Mail => ({
    id: `${accountId}:${remoteId}`, accountId, remoteId, sender: "Synthetic sender", address: from,
    subject, to: "reader@example.test", preview: subject, body: "Synthetic body beyond the preview",
    date: Date.now(), unread: true, archived: false, category: "important", relevance: 2, reason: "",
    snoozedUntil: null,
  });
  const cached = mail("a", "ci", "Build failed");
  const other = mail("b", "ci", "Build failed elsewhere");
  for (const id of ["a", "b"]) store.put("account", id, { id, email: `${id}@example.test`, provider: "imap", credentials: {} });
  for (const value of [cached, other]) store.put("mail", value.id, value);
  const newMail = new Map<string, Mail[]>();
  t.mock.method(providers.imap, "list", async ({ id }: { id: string }) =>
    [...(await store.readMail(id)), ...(newMail.get(id) ?? [])]);
  t.mock.method(providers.imap, "update", async () => { assert.fail("These actions must stay local."); });
  const tab = (id: string) => inboxTab(store.get("mail", id)!, store.all("rule"));
  const move = (tab: string | null, future = false, accountId = cached.accountId) =>
    call(`/messages/${cached.id}/inbox-tab`, "POST", { accountId, tab, future });
  assert.equal((await move("updates", false, "b")).status, 400);
  assert.equal((await move("updates")).status, 200);
  assert.equal(tab(cached.id), "updates");
  assert.equal(store.all("rule").length, 0);
  assert.equal(tab(other.id), "primary");
  assert.equal((await move(null)).status, 200);
  assert.equal(tab(cached.id), "primary");
  assert.equal((await move("updates", true)).status, 200);
  const rule = store.all("rule")[0];
  assert.ok(rule.excludedMailIds?.includes(cached.id), "a future sender rule leaves previous messages alone");
  const fresh = mail("a", "later", "Another build");
  newMail.set("a", [fresh]);
  assert.deepEqual(await syncMail(), { errors: [] });
  assert.equal(tab(fresh.id), "updates");
  assert.equal(tab(cached.id), "updates", "the single-message tab survives sync");

  const definition: AutoLabelDefinition = {
    accountId: "a", name: "Build failures", match: { kind: "filter", query: 'subject:"build failed"' }, tab: "newsletters",
  };
  const preview = async (definition: AutoLabelDefinition, edit?: Pick<AutoLabel, "id" | "revision">) => {
    const response = await call("/auto-labels/preview", "POST", { definition, edit });
    assert.equal(response.status, 200);
    return await response.json() as AutoLabelPreview;
  };
  const save = (token: string, applyPreview = true) => call("/auto-labels", "POST", { token, applyPreview });
  const first = await preview(definition);
  assert.deepEqual(first.matches.map(match => match.id), [cached.id]);
  assert.equal(store.all("autoLabel").length, 0);
  store.put("mail", cached.id, { ...store.get("mail", cached.id)!, unread: false });
  assert.equal((await save(first.token)).status, 409);
  const result = await save((await preview(definition)).token);
  assert.equal(result.status, 200);
  const label = await result.json() as AutoLabel;
  assert.equal(store.get("mail", cached.id)?.autoLabels?.[0].id, label.id);
  assert.equal(tab(cached.id), "updates", "an explicit user move outranks automatic routing");
  assert.equal(store.get("mail", other.id)?.autoLabels, undefined);
  const next = mail("a", "next", "Build failed again", "buildbot@example.test");
  const security = mail("a", "security", "Build failed: security alert", "security@example.test");
  newMail.set("a", [next, security]);
  assert.deepEqual(await syncMail(), { errors: [] });
  assert.equal(tab(next.id), "newsletters");
  assert.equal(tab(security.id), "primary", "security mail remains in Primary");
  const edit = { id: label.id, revision: label.revision };
  const updated = await save((await preview({ ...definition, name: "CI failures", tab: "updates" }, edit)).token, false);
  assert.equal(updated.status, 200);
  const revised = await updated.json() as AutoLabel;
  assert.equal(tab(next.id), "updates", "editing the tab retains prior matches");
  assert.equal((await call(`/auto-labels/${label.id}`, "DELETE", { revision: label.revision })).status, 409);
  assert.equal((await call(`/auto-labels/${label.id}`, "DELETE", { revision: revised.revision })).status, 200);
  assert.equal(tab(next.id), "primary");

  const ai: AutoLabelDefinition = { accountId: "a", name: "Hiring", match: { kind: "ai", prompt: "A person asks about an open position." }, tab: null };
  assert.equal((await call("/auto-labels/preview", "POST", { definition: ai })).status, 409);
  process.env.TYPESAFE_API_KEY = "synthetic-key";
  process.env.TYPESAFE_ENDPOINT = "https://sorter.example.test";
  let failLabels = false;
  t.mock.method(globalThis, "fetch", async (url: string, init?: RequestInit) => {
    assert.equal(url, "https://sorter.example.test");
    const { state, questions } = JSON.parse(String(init?.body)) as { state: string; questions: Record<string, unknown> };
    assert.ok(!state.includes("Synthetic body beyond the preview"));
    if ("category" in questions) {
      const hireMail = state.includes("open position");
      return Response.json({ model: "synthetic", answers: {
        category: { type: "choice", choice: hireMail ? "other" : "important" },
        reason: { type: "choice", choice: hireMail ? "Newsletter" : "Needs a reply" },
        relevance: { type: "score", score: hireMail ? 1 : 2 },
      } });
    }
    if (failLabels) return new Response("", { status: 503 });
    return Response.json({ model: "synthetic", answers: Object.fromEntries(Object.keys(questions).map(id => [
      id, { type: "choice", choice: state.includes("open position") ? "yes" : "no" },
    ])) });
  });
  assert.equal((await save((await preview(ai)).token, false)).status, 200);
  const hire = mail("a", "hire", "I’d like to discuss the open position", "applicant@example.test");
  newMail.set("a", [hire]);
  store.put("inboxAutopilot", "settings", { enabled: true, tabs: ["newsletters"] });
  failLabels = true;
  assert.match((await syncMail()).errors.join(" "), /Auto Labels.*retry/);
  assert.equal(store.get("mail", hire.id)?.autoLabelsPending?.length, 1);
  assert.equal(store.get("mail", hire.id)?.handled, undefined, "autopilot waits for pending Auto Label routing");
  failLabels = false;
  assert.deepEqual(await syncMail(), { errors: [] });
  assert.ok(store.get("mail", hire.id)?.autoLabels?.length);
  assert.equal(store.get("mail", hire.id)?.autoLabelsPending, undefined);

  delete process.env.TYPESAFE_API_KEY;
  const newsletter = mail("a", "digest", "Weekly newsletter", "digest@example.test");
  const alert = mail("a", "alert", "Automated deployment alert", "notify@example.test");
  const newPerson = mail("a", "new-person", "Hello from your new neighbor", "neighbor@example.test");
  const knownPerson = mail("a", "known-person", "Weekly newsletter", "friend@example.test");
  const sent = { ...mail("a", "sent", "Hello"), to: knownPerson.address, direction: "sent" as const };
  for (const value of [newsletter, alert, newPerson, knownPerson, sent]) store.put("mail", value.id, value);
  const decision = (id: string) => inboxDecision(store.get("mail", id)!, store.all("rule"));
  assert.deepEqual(decision(newsletter.id), { tab: "newsletters", source: "pattern" });
  assert.deepEqual(decision(alert.id), { tab: "updates", source: "pattern" });
  assert.deepEqual(decision(newPerson.id), { tab: "primary", source: "default" });
  assert.equal(protectCorrespondent(tab(knownPerson.id), knownPerson, correspondents([sent])), "primary");
  const add = async (value: AutoLabelDefinition, apply = false) => {
    const response = await save((await preview(value)).token, apply);
    assert.equal(response.status, 200);
    return await response.json() as AutoLabel;
  };
  const firstRule = await add({ ...definition, name: "Weekly", match: { kind: "filter", query: "subject:weekly" }, tab: "promotions" }, true);
  const secondRule = await add({ ...definition, name: "Digest", match: { kind: "filter", query: "subject:weekly" }, except: "from:friend@example.test", tab: "updates" });
  const control = (rule: AutoLabel, action: string, position: number) =>
    call(`/auto-labels/${rule.id}/control`, "PATCH", { revision: rule.revision, action, position });
  const bulk = async (label: AutoLabel) => {
    const { name, tab, accountId, match, except, id, revision } = label;
    const response = await call("/auto-labels/preview", "POST", { definition: { name, tab, accountId, match, except }, edit: { id, revision }, bulk: true });
    assert.equal(response.status, 200);
    return await response.json() as AutoLabelPreview;
  };
  const stale = await bulk(secondRule);
  assert.deepEqual(stale.changes?.map(item => item.id), [newsletter.id]);
  assert.deepEqual(stale.changes?.[0], { id: newsletter.id, subject: newsletter.subject, date: newsletter.date });
  assert.equal((await control(secondRule, "up", 2)).status, 200);
  assert.equal((await save(stale.token)).status, 409);
  assert.equal((await save((await bulk(secondRule)).token)).status, 200);
  assert.deepEqual(decision(newsletter.id), { tab: "updates", source: "auto-label", detail: secondRule.id });
  assert.equal(store.get("mail", other.id)?.autoLabels, undefined);
  const run = store.all("autoLabelRun").find(item => item.labelId === secondRule.id) as AutoLabelRun;
  assert.equal(run.count, 1);
  assert.equal((await call(`/auto-label-runs/${run.id}/undo`, "POST", { accountId: "b" })).status, 409);
  store.put("mail", newsletter.id, { ...store.get("mail", newsletter.id)!, unread: false });
  assert.equal((await call(`/auto-label-runs/${run.id}/undo`, "POST", { accountId: "a" })).status, 200);
  assert.equal(store.get("mail", newsletter.id)?.unread, false);
  assert.equal(decision(newsletter.id).detail, firstRule.id);

  assert.equal((await call(`/messages/${newsletter.id}/auto-label-exception`, "POST", { accountId: "a", labelId: firstRule.id })).status, 200);
  assert.equal(tab(newsletter.id), "newsletters");
  assert.equal((await control(store.get("autoLabel", firstRule.id)!, "pause", 2)).status, 200);
  const pausedMatch = mail("a", "paused", "Weekly newsletter briefing", "friend@example.test");
  newMail.set("a", [pausedMatch]);
  assert.deepEqual(await syncMail(), { errors: [] });
  assert.equal(store.get("mail", pausedMatch.id)?.autoLabels, undefined, "paused rule and sender exception prevent future matches");
  assert.deepEqual((await bulk(secondRule)).changes?.map(item => item.id), [newsletter.id]);
  assert.deepEqual(store.get("mail", newsletter.id)?.autoLabelExceptions, [firstRule.id]);
  assert.equal(tab(security.id), "primary");
});
