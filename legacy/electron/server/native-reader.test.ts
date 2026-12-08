import assert from "node:assert/strict";
import { test } from "node:test";
import { MAIL_HTML_LIMIT } from "../shared/mail-content.js";
import type { Mail } from "../shared/types.js";
import { nativeReader } from "./native-reader.js";

const mail: Mail = {
  id: "fixture:inbox/1", accountId: "fixture", remoteId: "1",
  sender: "Example Sender", address: "sender@example.test", to: "Indigo Lane <owner@example.test>",
  subject: "Update for Indigo Lane", preview: "", body: "Plain text for Indigo Lane.",
  date: 0, unread: true, archived: false, snoozedUntil: null, category: "important", relevance: 3, reason: "",
};
const hero = "https://images.example.org/hero.png";
const privateImage = "https://images.example.org/indigo%2520lane.png";

test("native model sends only allowlisted formatting, validated links, and eligible image URLs", () => {
  const html = `<p onclick="active()">Dear <b>Indigo</b> Lane
    <a href="http://example.org/info">Info</a><a href="javascript:active()">Bad</a>
    <a href="https://example.org/?email=owner%2540example.test">Private link</a>
    <img src="${hero}" alt="Hero"><img src="${privateImage}" alt="Indigo Lane">
    <img src="https://images.example.org/pixel.gif" height="2" alt="pixel"></p>
    <script>Active script</script><svg>Active SVG</svg><iframe>Active frame</iframe>`;
  const options = { accounts: [{ email: "owner@example.test", name: "Indigo Lane" }] };
  const normal = nativeReader({ ...mail, html }, { ...options, privacy: false, images: true });
  const visible = JSON.stringify(normal);
  assert.match(visible, /"tag":"b"/);
  assert.match(visible, /"href":"http:\/\/example\.org\/info"/);
  assert.ok(visible.includes(hero));
  assert.ok(visible.includes(privateImage));
  assert.doesNotMatch(visible, /pixel\.gif|onclick|javascript:|Active (?:script|SVG|frame)/);
  assert.doesNotMatch(JSON.stringify(nativeReader({ ...mail, html }, { ...options, privacy: false, images: false })), /"source":/);
  const privateView = JSON.stringify(nativeReader({ ...mail, html }, { ...options, privacy: true, images: true }));
  assert.ok(privateView.includes(hero));
  assert.match(privateView, /••••••••/);
  assert.doesNotMatch(privateView, /Indigo|Lane|indigo|owner%|sender@example\.test/);
});

test("native model keeps plain text for missing, dropped, or over-budget HTML", () => {
  for (const html of [undefined, "<script>Not visible</script>", "a".repeat(MAIL_HTML_LIMIT + 1), "<div>".repeat(60)]) {
    const model = nativeReader({ ...mail, html }, { privacy: false, images: true });
    assert.deepEqual(model.nodes, []);
    assert.equal(model.text, mail.body);
  }
  const tiny = nativeReader({ ...mail, html: `<img src="${hero}" width="1">`, images: [{ src: hero, alt: "" }] },
    { privacy: false, images: true });
  assert.equal(tiny.text, mail.body);
  assert.deepEqual(tiny.images, []);
});
