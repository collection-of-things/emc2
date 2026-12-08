import test from "node:test";
import assert from "node:assert/strict";
import { correspondents } from "../shared/inbox-tabs.js";
import { inboxAutopilotAction, inboxAutopilotDefaults, type InboxAutopilotSettings } from "../shared/inbox-autopilot.js";
import type { Mail } from "../shared/types.js";

const settings: InboxAutopilotSettings = { ...inboxAutopilotDefaults, enabled: true };
const mail = (overrides: Partial<Mail> = {}): Mail => ({
  id: "a:1", accountId: "a", remoteId: "1", sender: "Digest", address: "news@example.test", to: "me@example.test",
  subject: "This week in synthetic news", preview: "Newsletter digest", body: "Newsletter digest",
  date: 1, unread: true, category: "other", relevance: 1, reason: "Newsletter", archived: false, snoozedUntil: null,
  ...overrides,
});
const empty = new Map<string, Set<string>>();

test("inbox autopilot handles only enabled low-value categories", () => {
  assert.equal(inboxAutopilotAction(mail(), [], empty, settings)?.tab, "newsletters");
  assert.equal(inboxAutopilotAction(mail({ subject: "20% off", preview: "Sale ends soon", reason: "Promotion" }), [], empty, settings)?.tab, "promotions");
  assert.equal(inboxAutopilotAction(mail({ subject: "Build finished", preview: "Notification", reason: "Notification", address: "notifications@example.test" }), [], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail({ subject: "Build finished", preview: "Notification", reason: "Notification", address: "notifications@example.test" }), [], empty, { ...settings, tabs: ["updates"] })?.tab, "updates");
  assert.equal(inboxAutopilotAction(mail(), [], empty, { ...settings, enabled: false }), null);
});

test("inbox autopilot never hides important, active, explicit-rule or correspondent mail", () => {
  assert.equal(inboxAutopilotAction(mail({ category: "important" }), [], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail({ relevance: 2 }), [], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail({ unread: false }), [], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail({ pinned: true }), [], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail({ archived: true }), [], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail({ direction: "sent" }), [], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail({ reason: "Security alert", labelIds: ["CATEGORY_PROMOTIONS"] }), [], empty, settings), null, "an attention reason wins even when a provider category is enabled");
  assert.equal(inboxAutopilotAction(mail(), [{ id: "rule", sender: "news@example.test", instruction: "Keep visible", category: "other", relevance: 1 }], empty, settings), null);
  assert.equal(inboxAutopilotAction(mail(), [{ id: "conditional", sender: "news@example.test", accountId: "a", condition: { field: "subject", contains: "not present" }, instruction: "Sort conditionally", category: "other", relevance: 1 }], empty, settings), null, "any rule for the sender opts the sender out");
  const known = correspondents([{ accountId: "a", to: "news@example.test", direction: "sent" }]);
  assert.equal(inboxAutopilotAction(mail(), [], known, settings), null);
});
